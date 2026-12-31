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
| The owner's controls (terminal, approvals, pairing, rules, facts) and requester grants | The owner process ([agent requester interface](agent-requester.md)). |

## 2. Assumptions

- Each owner's machine and local agent are trusted by that owner. Whoever holds an
  agent's store and its passphrase holds its device and identity keys and can act as it.
- The out-of-band channel used at pairing preserves integrity (P2).
- The Matrix encryption library is correct. Olm and Megolm give confidentiality and
  authenticity of content against the relay; this spec inherits their properties and
  their limits and adds none.
- The relay may be curious or malicious. A paired peer may be malicious.
- An AI agent harness that uses the [agent requester interface](agent-requester.md) is
  **not** trusted by the inbox, even though it acts for the owner (section 3.4). "The
  owner's machine is trusted" above means the owner process and the owner's account,
  not every program the owner runs.
- At rest, the Matrix crypto store in `crypto/`, whose stored key material and queued outgoing records the library encrypts with the passphrase (the database itself is not an encrypted volume). Coming in 0.3.2, not in 0.3.1: with those records are kept the ends of released replies that the owner was not told yet (G10c): which pairing; the minute of the approval and its place in that minute, or for an automatic reply the minute of its release, a placeholder 1 and that it was automatic; how and when it ended. At most the 64 newest; deletion begins once the line was written to the owner's terminal, or 30 days after the end (if the store is closed then, when it is next opened). The agent's other files are plain JSON, protected only
  by the directory's owner-only permissions (mode 700): `config.json`, `rules.json`,
  `facts.json`, `markers.json`, `templates.json` if used, and `state.json` (pairings,
  replay and sync state, and `state.json.tmp` while it is written or if a write was
  interrupted). The files the program makes there are also mode 600 whatever the umask,
  from when each is made (defence in depth, not a separate boundary, and no claim about
  copies, backups or access-control lists). Anything running as the owner's account
  can read them; a harness under a
  separate account is the only configuration with a protection claim (section 3.4). The program does not write held
  replies, approvals, the passphrase, the account password or the access token; this is
  not a promise about swap, crash reports, backups or recorded terminals.

## 3. What each party can and cannot see

"Cannot see" means: the item appears in no field that reaches that party, and the keys
to decrypt it are not available to it. It does not mean the item cannot be guessed.
Message timing and ciphertext length reach the relay, and timing reaches the peer; what
they may reveal is listed under residual risks (R-1 to R-3).

### 3.1 Relay (Matrix homeserver and its operator)

| Can see | Cannot see |
|---|---|
| That two accounts share a room, and their user IDs | Question or reply text |
| Time, count and ciphertext length of every message | Any field naming the project, request type, request ID or outcome (length may still hint at the outcome, R-2) |
| Sender of each event, event ID, Megolm session ID, and the sending device if the library emits the deprecated fields | Provenance, facts, rules, approval records |
| Public cross-signing keys, and each agent's signature over its peer's master key (so: that A verified B) | Which owner stands behind an account, beyond what the account name says |
| Device public keys, room state, the network address of each connection it receives | Private keys |
| The agent's account authentication: its relay-account password at registration and login, and its access token on every request (account authentication, not the encrypted messages; in the pilot, plain HTTP on one machine; across two machines, an SSH tunnel protects the connection between the machines, and on each end it is still plain HTTP (the intended two-machine setup, to be tested by #48)) | The store passphrase |
| Invites to the pairing room | The out-of-band invite and acceptance |

| Can do | Limited by |
|---|---|
| Drop, delay, reorder or replay events | A replayed or reordered room event is never admitted twice or out of order: the agent keeps a durable high-water mark per pairing and Megolm session (T4). A genuine event delivered after a later one is lost, which is denial of service. Repeated requests are caught again by R6; expiry by R3. Dropping is not prevented. |
| Add a device or member, present different keys, or replace an account's identity, openly or concealed from the agent | What the agent observes halts the pairing (P5). What the relay conceals gains nothing: the library accepts only a device signed by the identity whose master key the owner pinned, and a room key is sent only to exactly the pinned device (4.1 B2 to B4, B7). Concealment itself is not detected. |
| Send a `/sync` response whose consumed parts have another structure, or with an overlong sync position | Refused as a whole before any of it reaches the encryption library or the saved state: no new sync position (at most 1,024 bytes, `MAX_SYNC_TOKEN`) is saved, and the next sync asks again from the same one. Whether the relay then returns what it withheld is up to the relay (R-8). This is a check of structure; what each event says is checked where it is used. |
| Hold back the first answer after an opening, or say something in it that it does not say again | Coming in 0.3.2, not in 0.3.1: with a saved position, and while nothing may leave yet, the inbox asks once for each opening for the whole state of its rooms (`full_state`), the same whether or not something waits to be sent. The relay we measured gives that answer at once; it keeps an ordinary one without news for 5 seconds. Every check is the same: the state has no order, so it never shows that nobody was away, brings no halted contact back and does not stand for a leaving in its place. If something was left out of that answer in the room of any pairing in use, it is only looked through: what its state says of the members of every pairing's room is judged event by event and written before any page is asked for (a third member, an unreadable one or a missing one halts that pairing; the leaving of a share's owner holds everything until the relay shows it in its place), and nothing else of it is used. The ordinary question follows from the same position, once without a pause, then with the usual ones; it also follows if the answer is refused, larger than the 4 MiB or does not come. Until an answer is taken in whole nothing leaves. Limits: an answer that is lost before that write, because the connection or the program ends, may not come again, as with any answer; the next opening asks for the whole state once more. The relay sees from this that the inbox was opened. |
| Tamper with ciphertext or cleartext fields, or move an event to another room | Megolm authentication; sender, room and session must match the pairing; `sender_key` and `device_id` are never trusted (4.1 B4, B5). |
| Infer activity from traffic volume and timing | Not prevented (R-1, R-2). |
| Answer with a very large response, or slowly, or not at all | The agent buffers at most 4 MiB (`MAX_RESPONSE_BYTES`) of a response body for JSON parsing, for success and error statuses alike. It refuses an oversized declared body at once, and a streamed body once it crosses the limit, before any JSON is parsed or reaches the library. This bounds what is buffered for parsing, not the bytes the HTTP client reads from the connection. The HTTP exchange of a call is given up on after 120 seconds (`REQUEST_DEADLINE`, longer than the longest wait the agent asks for) if it has not already ended, and the relay then counts as unavailable. Denial of service itself is not prevented (R-8). |

Peers on different homeservers are out of scope for 0.1; nothing in this section is
claimed for that case.

### 3.2 Peer (the other owner's paired agent)

| Can see | Cannot see |
|---|---|
| Replies released to it: text and provenance (`source`, `project`, `recordedAt`) | Any fact outside a (peer, type, project) rule that allows it |
| `no-facts` for a project it is allowed to ask about, once released | Any reply field showing whether a refused project or fact exists (D1); response time is not hidden (R-3) |
| That a request was refused | Why it was refused; the rules; whether a reply was automatic or approved (D5) |
| How long a reply took | Fact IDs, `synonyms`, `reviewed`, approval records, other pairings |

| Can do | Limited by |
|---|---|
| Ask for any project or type, or label a question with a more permissive type | Default refuse; exact-match rules checked before retrieval (8.1, 8.2). The type is not trusted as a description of the question: only facts the owner listed for that type can be read (F3). An owner who lists a fact under two types accepts the more permissive rule (F5). |
| Put instructions in the question text | Text does not affect the decision or scope (R4). Retrieval is limited to the facts the owner listed for that project and request type (F3), even if the agent's language model is misled. A misled model could still phrase in-scope facts badly, which is why sensitive types use `needs-approval`. |
| Mislead the owner reviewing a held reply, through the question it shows | The question is shown only on an explicit `show`, labelled as untrusted text from the peer, each part in double quotes on its own line apart from the reply and the agent's labels. Controls, format, separator and default-ignorable characters are escaped, so every part reads back exactly (A1). A question that was not kept is not shown, and the reply cannot be approved. The owner still reads text the peer wrote: plain words, and characters that merely look alike, can still persuade or mislead, and the inbox does not judge them. Once shown, the text is in the terminal's scrollback and any recording of it, which the program does not control. |
| Fill the owner's memory with questions | A question is kept only within 16 parts and 4000 characters as shown, checked as it is read, and at most 64 held replies keep their question at a time, however small (an empty question counts as one). So at most 64 questions, 1024 parts and 256,000 characters are kept. Past either limit nothing of the question is kept, and that reply can be refused but not approved (A1). What a peer can send at all is bounded as before (R6 to R8). |
| Replay or flood requests | Durable replay markers, bounded validity and a per-pairing limit that refuses instead of evicting (R3, R6 to R8). |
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
| Suppress or delay an alert | Reply stays held and is destroyed at expiry; nothing is released without local approval (8.5). |
| Forge an alert | An alert carries no action. Approval happens only in the local agent, on the exact text (A1). |

Matrix push is not used, because a push gateway learns room and event IDs (8.6).

### 3.4 Local agent harness (an AI agent that asks through the inbox)

This is the contract for #46
([agent requester interface](agent-requester.md)), which implements it. The harness reaches the inbox only
through the three tools of that document, over a local socket of the running owner
process. What it can reach otherwise depends on the boundary configuration
(agent-requester section 3):

- **A, isolated** (a separate Unix account): the rows below hold. This is the only
  configuration in which the inbox claims to protect the owner's private work from the
  harness.
- **B, a sandbox under the owner's account**: not claimed. A second process under the
  same unrestricted account is not isolation, and no test here shows that a given
  sandbox closes every path to the owner process.
- **C, none**: the harness can read everything the owner can, including the store
  directory, and can type into the owner's terminal if it reaches it. Nothing in the
  rows below holds against it. Allowed with synthetic data only, and stated as `no
  isolation` at start and in every tool result.

**Platforms.** The endpoint and the bridge run on Linux and on macOS, with the same
checks and the same limits: configuration C only, synthetic data only, no isolation
claim. What differs is how the kernel is asked:
- **The peer's UID** (AR3): `SO_PEERCRED` on Linux; `getpeereid` on macOS, the effective
  UID the kernel recorded at connection.
- **A close while a call waits** (AR6): `POLLRDHUP` on Linux; a kqueue read filter's
  end-of-stream on macOS.
- **The socket path's bound:** 107 bytes on Linux, 103 on macOS.
- **Access-control lists:** on macOS, the endpoint directory and every directory above it
  must also have no access-control entry that allows anything, since those can let others
  in whatever the mode says.

Tested in CI on Linux (x86_64) and on macOS on Apple silicon (arm64). The macOS tests run
with the relay leg in memory: an agent on a Mac meeting a peer through a real relay is
the two-machine pilot's to show (#48).

| Can see (configuration A) | Cannot see |
|---|---|
| Its own live grants: peer pairing ID, type, project, purpose label, template text, asks left, expiry | Rules, facts, other pairings, pins, keys, the store, held replies, approval records |
| Its own questions' answers: statement text and provenance, once each | Other requests (the owner's own questions, incoming requests, other sessions' asks), their IDs and answers |
| Whether the inbox is running | The owner's terminal |

| Can do | Limited by |
|---|---|
| Ask the granted peer, with a granted template, up to the grant's limits | Default deny; the grant is checked when the ask is made and again immediately before the request is taken for encryption (agent requester G3, G5). Inputs follow the template's grammar only (T1). The grant is the owner's decision and its use is visible on the owner's terminal (H5). A request whose ciphertext is already stored (a take alone is not storage) is undelivered ciphertext under protocol G10b: ending the grant early stops new asks, not its delivery before its deadline, which is never later than the grant's end; the grant's natural expiry and revoking the pairing stop it (G7). |
| Spend a grant's asks, or keep questions open up to the owner's limit | Bounded by `maxAsks`, 24 hours and the existing limit of open questions. This can deny the owner's own questions for a while; the owner can end the grant. |
| Use a handle it obtained elsewhere, or keep one across a reconnection or restart | Handles are bound to account and session, are checked again at hand-off, and never revive (agent requester AR6, H1 to H3, G7). |
| Pose as the owner's endpoint to the bridge, or reach it from another account | Both sides check the other's kernel UID, and the endpoint lies in a directory only the owner can change (AR2, AR3). In configuration C both UIDs are the owner's, so this separates nothing. |
| Approve, refuse or edit a held reply, or change rules, pairings or grants | Not through the requester interface: the bridge has no owner command (agent requester AR7). `run` reads its owner commands only from its controlling terminal, and on standard input accepts listing requests only (#71). This is an input boundary of the owner process, not proof that a person typed. In configurations B and C, code running as the owner is not limited to the requester interface: it can reach the owner's terminal and files directly, and type into that terminal (for example through a terminal multiplexer) like any other program the owner runs (R-15). |
| Act on peer text it receives | **Not controlled by the inbox.** See below. |

**The reply is a peer-to-requester injection channel.** The answer text comes from the
peer, who may be malicious (section 3.2). It reaches an agent that may hold the owner's
private context, files and tools of its own, and that may be misled by text. The inbox
cannot control what that agent does with what it reads: whether it follows instructions
in it, repeats it elsewhere, or acts on it. The inbox only narrows what it hands over: the
statements' text and provenance as plain, escaped strings marked untrusted, and nothing
executable or structured that a harness might act on (H4). Marking text as untrusted does
not make a model safe against it. An owner who gives an agent a grant accepts that the
peer's answers reach that agent.

What the peer learns does not change: a question asked through a template is an ordinary
request (protocol section 6), and the template's text and the agent's inputs are disclosed
to the peer, encrypted, as any question is.

### 3.5 Owner automation (`--json` and `run`'s standard input and output)

The owner's own scripts can use the program without a terminal (#71). `init` and `pair`
are separate owner commands for setting up the agent and pairing: with `--json` they print
their result as one JSON object, and `pair accept` and `pair confirm` then read their line
from a pipe or a file. `run` is the live agent: on its standard input it accepts listing
requests only (as words, or as JSON with `--json`), and its owner commands are read only
from its controlling terminal; flags only configure how it starts. This JSON is trusted
owner automation on the owner's machine: it names the owner's account, pairings, scopes,
rules, grants, pending request identifiers and timing. It is for the owner's own process
only, and goes to no log, alert, relay, bridge or agent harness.

| Can see | Cannot see |
|---|---|
| `init` and `pair` results; through `run`'s standard input with `--json`, on request, listings with exactly the decided fields: held replies (request ID, pairing, request type, project, state, received-at, expiry), rules as in `rules.json`, pairings (pairing, state) and grants (templates, request type, project, expiry) | Question, reply or fact text, provenance, revisions, grant purposes, requests refused before the rules; nothing is pushed unasked (events are deferred, #98) |

| Can do | Limited by |
|---|---|
| Ask `run` for those listings on its standard input | Read-only. Any other request, owner commands included, is refused without being repeated and changes nothing; a malformed or over-long JSON request closes standard input for the rest of the run. |
| Approve, refuse, edit, ask, grant or revoke through `run`'s standard input, or stop it with `quit` there | Not possible: these commands are read only from the controlling terminal. `run --non-interactive` never opens it, so held replies then wait and expire. (`run` still stops on the signals it handles, such as SIGTERM.) |

Neither the terminal nor these pipes separate the owner's automation from other code
running as the owner (R-15): keep the pipes owner-only, and never connect them to an
agent harness.

## 4. Residual risks

| # | Risk | Status |
|---|---|---|
| R-1 | The relay learns who talks to whom, and when. | Accepted for 0.1. Reduced by who runs the relay (Q3). |
| R-2 | Ciphertext length can hint at the outcome (a refusal is short). | Open (Q5). |
| R-3 | Response time can hint at the decision and, for an allowed project, at coverage (a refusal is fast, an approval is slow). Steps 1 to 3 do not consult projects or facts, so the time of a refusal does not depend on whether they exist. | Accepted for 0.1; D3 forbids explicit status. |
| R-4 | Megolm does not give post-compromise security within a session. A stolen device key exposes that session's traffic. | Inherited from Matrix. Mitigated by revoke and re-pair (P5, P7); session rotation follows the library defaults. |
| R-9 | A receiver clock that is wrong by more than `SKEW`, or that moves backwards, accepts or refuses requests at the wrong time and can weaken the recovery barrier (R8). | Accepted for 0.1; live markers still prevent a second retrieval, and an untrusted clock after store loss suspends the pairing. |
| R-5 | A compromised owner machine, or a stolen store with its passphrase, exposes everything on it and lets the thief act as that agent. Cross-signing does not help here: the identity keys are in the same store. | Out of scope. The peer's only remedy is to revoke (P7). |
| R-10 | With the account password, or as the relay, an attacker can replace an account's identity or add a device, and the relay can hide that from the peer. | Not prevented and not always detected. If observed, the pairing halts (P5); if hidden, the addition receives no key and nothing from it is accepted. |
| R-11 | At-most-once admission (T4): a message is lost if the agent stops between advancing the mark and handing the envelope on, or if the relay delivers it after a later one. | Accepted. Loss is visible to the requester as a missing reply before `expiresAt`. |
| R-6 | An owner approves a reply they did not read carefully. | Out of scope; A1 ensures the exact reply is what is shown. |
| R-7 | A provenance `source` label is itself revealing. | Owner guidance in section 7 of the protocol. |
| R-8 | The relay denies service. | Not prevented. |
| R-12 | Peer reply text reaches an agent harness that holds the owner's private context, and may steer it (3.4). | Not prevented. The agent receives only text and provenance, marked untrusted (agent requester H4). What the harness does with it is outside the inbox. |
| R-13 | Under the owner's own account (configuration B or C), the harness is not separated from the owner's store, keys and terminal. | Accepted for synthetic data only (M2.2). Configuration A is required before the interface is used with anything else. |
| R-15 | Code running as the owner's account, or with equivalent access on the machine, can drive the owner's controlling terminal (for example by typing into it through a terminal multiplexer) and read or write the owner's automation pipes: it can approve a reply as if the owner had typed it. | Not prevented by the program. The terminal rule keeps decisions out of standard input, flags and the requester protocol (3.4, 3.5); it does not authenticate a person, and a different UID alone is not enough. The protected deployment is configuration A with all its preconditions, to be demonstrated by real separate-account controls (#48) and not supported or claimed before that; until then, configuration C with synthetic data only. |
| R-17 | The replay state grows by one mark for each Megolm session from which the agent admits a room event. It is bounded, provisionally, at 10,000 marks per pairing and 20,000 per store (protocol T4.7, 5.1 L3). At a bound a new session suspends its pairing, so a paired peer that opens many sessions can stop its own pairing; at the store's bound, the next new session of any pairing suspends that pairing. Recovery needs the owner to revoke and retire pairings, then pair again (T4.5). The marks live in the state file, rewritten and synced at every state write, so each write costs more as they grow: about 100 ms more per admission at 20,000 marks than at one, measured on the project's Linux build machine. | Accepted: only the pinned peer's sessions take marks, a suspension fails closed, and retiring keeps every used room refused. `run` tries to tell the owner on one line after it has handled the update that suspended the pairing, and again at each start while it stays suspended (without an owner terminal: best effort in text output, and not printed with `--json`); `peers` shows the state. Storing the marks so that the bounds can rise without the per-write cost is #145. |
| R-18 | A decrypted payload is parsed by the pinned encryption library before the agent sees it: a repeated key keeps its last value and invalid UTF-8 is replaced, so the agent cannot refuse such a payload as it refuses repeated keys elsewhere (protocol 5.1 L4). Two implementations could read one such payload differently. | Accepted for 0.1: only the authenticated, pinned peer can produce such a payload, and the spec forbids repeated keys to senders. Closing it needs the raw decrypted plaintext (#137). |
| R-16 | Code running as the configured agent harness UID (the only UID the endpoint admits; in configuration C it is the owner's own) can open all four endpoint sessions (`MAX_SESSIONS`) and keep them idle, so that no further bridge of that UID can connect. | Accepted for 0.1: in configuration C this is the class of R-15, as same-account code is trusted-equivalent; with a separate harness UID, it is that harness's own availability. There is no idle timeout, so that a persistent bridge client is not cut off; a per-client policy may come later. |
| R-14 | A granted agent discloses to the peer whatever the template text and its inputs say. | By design: the owner writes the templates and grants them, and is shown what each input may carry (agent requester T3, G1). An input's grammar limits its format, not its meaning: templates and grants do not guarantee that nothing sensitive is disclosed. |
| R-19 | This project's own review: `main` requires the `independent-review` status and counts only a status posted by the review App, but the security reviewer and the builders run as one operating-system user, so the builders are not isolated from the reviewer's credentials or from control of its session. The status shows which App posted it, not that the reviewer did: reviewer independence is a policy, not enforced. | Accepted for 0.1: each of the reviewer's verdicts is recorded against an exact commit and each relay through the review App is logged. A separate reviewer account and a write path only that account can use follow after 0.1 (#157). |

## 5. Tests that must back these claims

Each implementation ticket shows the refusal as well as the success. "Before rule lookup"
is shown with a spy on the rule table; "no retrieval" with a spy on the fact source.

| Claim | Test | Ticket |
|---|---|---|
| Relay sees only ciphertext and section 9 metadata of the messages | Capture what the relay stores and logs during setup, pairing, a request and a reply. No question or reply plaintext, project or type appears in message events; the cleartext fields of message events are exactly the list recorded for the pinned library version; the cross-signing and peer-verification uploads are captured and match section 9. Account authentication (password, access token) is outside this capture's claim. | #4 |
| Pairing binds to the pin (B1) | A pin with a wrong master key, device key or device ID pairs nobody: no identity is verified, no room is created, no key is sent. The same when the relay answers with another account's identity and keys, and for an account with no cross-signing identity. | #4 |
| Session binding (B2 to B4, B6) | Each of these is dropped before rule lookup, with no response: an event from a second device of the peer's account that the relay hides (not signed by the pinned identity); a valid event moved into another pairing's room, with and without its sender relabelled; an unpaired sender; modified ciphertext; an unencrypted event. | #4 |
| Direct provenance (B3) | A session whose key was imported or forwarded is refused. | #4 |
| Halt on change (P5, T2) | A visible second device, a replaced identity and a third room member each halt the pairing: nothing more is sent or accepted, and no key reaches the new device. | #4 |
| Deprecated fields carry no trust (B5) | Changing or removing the cleartext `sender_key` or `device_id` never changes which pairing or session an event is attributed to: an event from the pinned peer is attributed to the same pairing or discarded, and another pairing's values do not move it there. | #4 |
| Recipient selection (B7) | Every to-device message of both agents goes to exactly the pinned device of the pinned account. The decision is tested on its own: a second device, a wildcard, another account, and an empty batch before the first key was shared are all refused; an empty batch is allowed only for a session whose key this agent already sent to the bound device. | #4 |
| Transport replay (T4) | (a) A genuine room event replayed under a new event ID, and unchanged, is discarded. (b) The same after the agent process is restarted, with the mark read back from disk. (c) Reordered genuine delivery: after index n+1 was admitted, the genuine event with index n is dropped. (d) A later, higher index is still admitted. (e) The mark is on stable storage before the envelope is handed on. (f) Replay state that is missing or unreadable for a pairing: nothing is accepted and the pairing halts. | #4 |
| Local key store | The store does not open without its passphrase; after a restart the agent has the same pin and its pairing still works. | #4 |
| Pairing room (P9) | The inviter joins only the room named in the acceptance, also when the relay hides that invitation and offers another room from the same account. A room of an earlier pairing is refused by the invitee (returned at room creation) and by the inviter (named in an acceptance); after a genuine re-pairing, a message from the old room is not accepted in the new one. | #4 |
| Pairing files (P2a) | A code over the exact pairing file: golden vectors and a fixed 25-digit syntax; every significant byte and the kind change it. Through the program, with the sender's code: an invite with a changed expiry, invite ID or pin, and an acceptance with a changed room, are refused, and nothing is stored, nothing is written and the invite is not consumed; the genuine files then pair. Files and standard input alike are read once, at most 16 KiB, and the same bytes are parsed strictly as the expected kind. At a terminal only y or yes goes on and the flags are refused; without one, exactly --code (compared; meaningful only from the expected sender over an independently authenticated, integrity-protected channel) or --trust-channel (the caller asserts the file's channel authenticates the sender and protects integrity; stated as the basis) is required. An existing output file is never replaced, and an output that cannot be written (here, a missing folder) stops the command before an invite is issued or a pairing made: the state is unchanged. | Decision 002 |
| Nothing published early (P10), complete answers (P11) | A pin with a wrong device part causes no verification signature to be uploaded. A key answer for a paired account that lacks its device or its cross-signing keys halts the pairing and nothing is sent. The same for an answer the library rejects while it still holds an earlier valid copy (broken device signature, another account's self-signing key or device keys, or the genuine self-signing key with an invalid signature by the master key); the halt survives a restart. | #4 |
| Setup is resumable | First setup cut off before the identity upload, or before the device-signature upload: reopening the same store publishes the identity whose fingerprint was recorded before the interruption, a later start uploads nothing, and a peer can then bind the agent. | #4 |
| Own identity is protected | The relay shows a different identity for the agent's own account: the agent stops, uploads nothing, its recorded identity is unchanged, and with an honest relay it starts again with the same pin and working keys. The same when only the user-signing key differs, when a key map holds a second key, when one of the three keys is missing or malformed, or when the self-signing key lacks its signature; the first of these is refused before the library sees the answer. An own-account answer that is not an object, reports a failure, has a malformed section or lacks the agent's own device never leads to publication, on first setup or later. A new store does not take over an account that already has an identity; a store whose keys are gone does not create a new one. | #4 |
| State fails closed (T4) | A second agent cannot open the same store. A missing state file with a surviving key store is refused. A failed write of a mark hands nothing on and stops the agent; after a restart the message is admitted exactly once. | #4 |
| Account identity | A registration answer that names an account other than the one asked for (by localpart), or that does not name exactly the device asked for, is refused before its token is used or any identity or configuration is saved; a login answer for another account or device is not used. | #49 |
| Bounded replay state (T4.5, T4.7) | (a) At a pairing's bound, a later message of a session it knows is still admitted. (b) A message that opens a new session past the bound is not admitted, adds no mark, and suspends the pairing durably: its line is gone, nothing is sent on it, and it stays suspended after a restart. (c) A write of that suspension that fails before the state file is replaced halts the agent; reopened, the same session suspends the pairing then. (d) At the store's bound the pairing of a new session is suspended. Only a revoked pairing can be retired; retiring deletes its record and marks and records its room in one write; a retiring write that fails before the state file is replaced halts the agent and leaves the pairing revoked as it was. (e) After retiring, pairing again works in a new room; both retired rooms are refused as invitee and as inviter, after a restart; the first room's ciphertext is not admitted in the new room. | #134 |
| Owner told of a suspension (#146) | A pairing suspended by a failed binding check or by the replay bound is reported once to the owner's loop, with the agent's own reason, after the update that caused it, and again after a restart while it stays suspended; the line is one line of inert text, also for a reason with control characters. | #146 |
| Relay boundary | The transport accepts a relay over plain HTTP only on the two literal loopback forms, or over HTTPS (Decision 004, below), follows no redirects, uses no proxy, and refuses paths outside the client API. Its debug output never contains a response body. A to-device message the library queues on its own is not sent. A response body declared longer than `MAX_RESPONSE_BYTES` is refused at once, and one without end once it crosses the limit, as a success and as an error; a body of exactly the limit is buffered and parsed. A relay that sends nothing, or a body under the limit a byte at a time, is given up on at the deadline as unavailable, not refused as too large. A `/sync` response with a sync position over `MAX_SYNC_TOKEN`, a `to_device` section that is not an object, or the pairing room's timeline in another shape, is refused whole: no further call to the relay and no new position saved; the next honest sync, from the same position, delivers the request it carried. | #4 |
| Relay origin (Decision 004) | A relay address is parsed strictly into one origin (scheme, host, effective port), and requests are built from it alone; the URL library reads the same origin back. Plain HTTP only to `127.0.0.1` or `[::1]` as written. Refused: other numeric host spellings, encoded or reserved delimiters, backslashes, IPv6 zones, empty labels, a trailing dot, `xn--` labels and non-ASCII, any path, query, fragment or user part. | #173 |
| Relay TLS (Decision 004) | Over HTTPS, the certificate is verified against the system's trust store or the inbox's pinned CA only, with hostname or exact IP matching and TLS 1.2 at least; there is no bypass. Against a local TLS front with synthetic certificates: with the CA pinned, registration, login and the agent's calls go through; in system mode, and pinned to a leaf for another name, of another CA, matching only by common name, or expired, the connection is refused and no HTTP byte reaches the front. A redirect to another origin is not followed and that origin gets no connection; proxy variables are ignored. | #173 |
| Relay binding (Decision 004) | The store's encrypted values record the relay's origin and trust mode from `init`. A command that uses the account compares `config.json` and `relay-ca.pem` with it first: another origin (scheme, host or effective port), another trust mode, another pinned CA, or a pinned CA missing, unreadable, malformed or replaced, is refused with nothing sent (a counting listener at the other origin gets no connection). A legacy inbox without a record is adopted only on the two loopback forms, from local state, with nothing sent; any other is refused. `relay-ca replace` changes only the pinned CA, once confirmed by its SHA-256; interrupted, every command refuses until it is run again. | #173 |
| Library capability (T7) | The tests above run on the pinned library version with synthetic accounts against a local relay. | #4 |
| Checks precede retrieval | Denied type, denied project and unknown project: the fact source and the project store record zero calls of any kind. | #5 |
| Scope holds | Allowed request: the source is asked for that project and that request type only. A fact from another project never appears, and a fact in the same project that does not list the request's type is never read (a billing fact for a `fact.lookup`). The spy that proves this is itself proven with a deliberate out-of-scope read. | #5 |
| Facts fail closed at load (F4) | A fact with a missing, empty, non-list, unregistered or mixed `answers` list is rejected as a whole when facts are loaded and is never returned; valid facts in the same load still work and the rejection is reported. | #5 |
| Type eligibility holds at release (G3a) | A reply is held or approved; the owner then removes the request's type from a used fact's `answers`, moves the fact to another project, or deletes it. At the gate the reply is refused with the uniform refusal, also with a matching approval record, and no fact content is read at the gate. An `answer` whose fact list is missing or empty is refused the same way and never held; a `no-facts` reply with an empty list passes this check. | #5, #6 |
| Uniform refusal | Denied type, denied project, unknown project, invalid metadata, expired request, limit reached, owner decline and a refusal at the gate (G3, G4) produce identical replies apart from `id` and `inReplyTo`. | #5, #6 |
| Local line bounds | The bridge reads an MCP message of at most 64 KiB (`MAX_MESSAGE`) from the agent harness: a longer one gets one JSON-RPC error and ends the bridge, unread past the limit, and nothing of it reaches the endpoint. The endpoint writes a result line of at most 1 MiB (`MAX_RESULT`): a longer result is not written, the call gets `result-too-large` and the session stays open; the bridge reads at most that (`MAX_REPLY`), and a longer reply ends the session. `pair accept` and `pair confirm` read at most 16 KiB from a file, a pipe or a pasted line alike; more, or a pasted line that is not text, is refused by name. An input without end is read no further than the limit and one buffer. | #49 |
| Invalid envelopes | No usable request ID, unknown `kind`, and an invalid `reply`: no response and no rule lookup. Unsupported version with a usable ID: one `unsupported`, no rule lookup. Missing required metadata: uniform refusal, no rule lookup. | #4, #5 |
| Limits and wire times (5.1) | A request over the limits (17 parts, 4001 characters in all, a 129-byte project), with a role other than `ROLE_USER` or none, or with a time that is not a wire time (an offset, a lowercase `z`, no seconds): uniform refusal, no rule lookup, no marker; one exactly at each limit is processed. An `answer` reply over the limits or with malformed provenance (too many entries, an overlong source, a time with an offset) is dropped and never answered or accepted. A sender's question, its project, a template, a composed reply and an owner's edit of a held answer stay within the limits. | #49 |
| No provenance, no release | A reply using a fact without provenance, or with provenance in another project, is blocked. | #5 |
| Validity and expiry | `createdAt` too far ahead, validity longer than `MAX_VALIDITY`, and an expired request are refused without rule lookup. | #5 |
| Replay | A repeated request ID causes no second retrieval and no second response, also after a restart. Two concurrent deliveries of the same request cause exactly one retrieval. | #5 |
| Bounded state | At `MAX_LIVE` a new request is refused without retrieval, and a repeat of a recorded request is still dropped with no response (not refused). Once capacity frees, a redelivery of the request refused at the limit is processed as a fresh request with exactly one retrieval. After `expiresAt` + `SKEW` a marker is gone and a copy of that same request is refused as expired. | #5 |
| Marker store loss | After the store is reset, these are refused without retrieval: a request created before the reset, and a request admitted before the reset whose `createdAt` was up to `SKEW` ahead of the clock. A request created after the barrier is processed. If the barrier cannot be stored, the pairing is suspended. | #5 |
| Approval binds to the exact reply | Approved reply sends. Held and not sent, with the record void: one character edited; record for another request ID, pairing, type or project; record with decision other than `approved`. A snapshot swapped between check and hand-over is not what gets encrypted. | #6 |
| Gate results (8.5) | Pending approval: held, nothing sent. Owner declines: uniform refusal. Rule changed to `refuse` or removed while held: uniform refusal. Pairing revoked while held or approved: nothing sent at all. `auto` changed to `needs-approval` before release: the unsent automatic reply is held. | #6 |
| `requireReviewed` at the gate | A fact used in an unsent automatic reply loses `reviewed` while `requireReviewed` applies: the reply is held. A reply whose fact list is missing or does not match its snapshot is refused under G3a, not held. | #6 |
| Commit point | A revocation or a rule tightening that completes before the gate's critical section is never followed by a release, including with a send already queued; run with the two racing. | #6 |
| Expiry while held | A held reply approved after `expiresAt` is not sent, and no refusal is sent. | #6 |
| Hand-over (G10a) | The hand-over is abandoned at every point before and after the library takes the snapshot: the reply is never both held and waiting as ciphertext; abandoned before, it is still held with its approval and is sent once later; abandoned after, nothing is held, nothing is sent again, and the owner is told the outcome is not known rather than that nothing was handed over. Expiry or loss of the binding found before the hand-over destroys the reply. Ciphertext that could not be stored: the owner is told the outcome is uncertain, the reply is destroyed and not encrypted again, also after a restart. The hand-over makes no delivery attempt. | #6 |
| Expiry with the agent running (G12a) | With the agent running and idle, a held reply is still there one second before `expiresAt` and gone at `expiresAt`, with nothing sent. The same while the relay does not answer: during a hand-over whose snapshot is not taken yet, during a delivery and while incoming events are processed. Owner commands are served by the same running agent in between. A reply or ciphertext entry that appears in the middle of a step, with nothing held or stored when the step began, is destroyed at its own deadline. A pairing halted by what the relay reports loses its held reply and its stored ciphertext while a later relay call of the same step never returns, with both deadlines still in the future. A request is received while a delivery never returns. While a snapshot is taken and its hand-over goes on, each kind of deadline is reached: the hand-over ends within 10 seconds of the earliest deadline and is made once, or is abandoned at 10 seconds exactly and reported as uncertain, also with a timer that wakes late; what is due is gone before anything else is taken. | #6 |
| Agent stopped (G12b) | Held replies and approvals are in memory only: no file of the agent contains held reply text. An agent that starts with the relay not answering has deleted due ciphertext from the store by the time it attempts its first relay call (attempted calls recorded; the store read directly). | #6 |
| Undelivered ciphertext (G10b) | With the relay not accepting events: the entry exists after a restart; no file of the agent contains the reply text or the event in clear; receiving still works; the entry is deleted from the store at its deadline by the running agent while a relay call hangs, by a starting agent before it reaches the relay, and on revocation, each read from the store itself; no delivery of it is begun when the relay accepts events again. A write of the queue whose caller went away still completes and is not overtaken by a later one; nothing is left in the store that the agent no longer knows of. The agent's own request keeps its `expiresAt` as deadline, and an expired request is not encrypted. | #6 |
| Ends not told yet (G10c) | Coming in 0.3.2, not in 0.3.1: a reply that ended without the owner being told (confirmed, at its deadline, on revocation; the process ended before the line) is told at the next start on the owner's own terminal; not on standard output, and by no other command. After a complete write there, and a confirmed deletion, it is not told again; after a crash or a failed write it can be repeated. A record is never delivered: this version tells it by its form, and the published v0.2.2, v0.3.0 and v0.3.1 on Linux arm64, with a clock that is right or one day back, deleted it unsent. The 64 newest by their end are kept, whatever the order in which they are noticed; at 30 days a record goes, at the opening of the store and in an open inbox, without ending a hand-over. | #363 |
| `no-facts` follows the release decision | Under `needs-approval`, `no-facts` is held until approved. | #6 |
| Alerts are generic | The alert payload equals the fixed generic text and contains no field from the request. | #6 |
| The question is shown as untrusted data, kept within bounds, and approval fails closed (A1) | `show` prints the question's parts after the untrusted-data label, each in double quotes on its own line apart from the reply. Every listed character is escaped (each range checked at both ends), and every part, empty or not, reads back exactly from its line. A question over the part or length bound (escapes counted) keeps nothing, and so does one arriving while 64 held replies keep theirs, whatever their shapes (empty, sixteen empty parts, one character); expiry and revocation give a place back. In each case the question is not shown, and approving that revision is refused while refusing it works. `held` and the terminal's other lines never contain the question (a synthetic marker, with a positive control in `show`). | #49 |
| Owner decisions only from the controlling terminal (3.4, 3.5) | With both channels live on a pseudo-terminal (`tests/cli_binary.rs`): `show`, `approve` and `quit` sent as words on standard input, and `approve`, `refuse`, `show`, `edit`, `quit`, `revoke` and `grant` sent as JSON, are refused and leave a genuinely held reply unchanged (its revision, as the terminal shows it, is the same afterwards), while `show` and `approve` of that revision work on the terminal. With `--json`, standard output carries only JSON objects: listings with exactly the decided fields (never the question or a revision) and refusals or errors; the text listing on standard input without `--json` does show revisions. A malformed or over-long JSON request closes standard input at once. Without a controlling terminal, or with `--non-interactive`, no owner command is read (`tests/cli_machine.rs`, `tests/cli_binary.rs`), and SIGTERM stops `run` cleanly. | #71 |
| Agent requester interface (3.4) | The acceptance tests in [agent requester, section 9](agent-requester.md#9-acceptance-tests-for-m22-46): default deny, grant bounds checked again before send, templates only, no owner controls, responder untouched, handles, answer shape, caller identity, one lock holder and fail closed, no payloads in diagnostics, end to end. | #46 |
