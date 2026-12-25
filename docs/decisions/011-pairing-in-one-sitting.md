# Decision 011: pairing in one sitting

Status: proposed, 2026-12-11. The Product Lead agreed the direction (A for v0.2, B as a
flagged pilot in #219's round). review-security approved A's design (e100c542); B is its
own, closed design gate.
Issue: #175. It re-opens Decision 002, section 3d.

## The problem

Pairing today (Decision 002, section 3; protocol 4, P2a) is two files and two 25-digit
codes:

1. Alice writes an invite file and sends it to Bob; she reads him its code, 25 digits.
2. Bob's agent checks the code, binds Alice, makes the pairing room, and writes an
   acceptance file; Bob sends it back and reads Alice its code, 25 digits.
3. Alice's agent checks that code, binds Bob, and joins the room.

That is safe over any channel for the files, because the codes are compared over a
channel on which the two recognise each other (a call, or in person). It is also two
attachments to send and find, two round trips, and fifty digits read aloud. The guide's
evaluations (006, 008) ran on one machine, where the files never had to travel: nothing
yet measures what two people find slow. The pilot round below is for that.

**Outcome wanted (#175):** two people pair in one sitting, through a channel they already
use; a compared code stays the check; the relay gains no new trust.

## What must stay true

- Each side ends with the other's **pin** (user ID, master key, device ID, device key,
  protocol 4) exactly as its owner meant it, and the pairing room is named out of band
  and new (P9).
- Nothing is bound, stored, signed or sent for a pairing before the owner's comparison
  succeeds; a failed comparison consumes nothing (P2a).
- The relay, or whoever carries the messages between the two people, can at most stop
  the pairing; it cannot make either side pin a key that is not the other's, unless it
  makes a code the two people compare in full come out the same.

## Two ways

### A. The same exchange, as text

The invite and the acceptance become a text block each: exactly today's bytes, encoded, to
paste into the chat or mail the two already use (the spec's example invite and acceptance
are about 290 bytes each, so about 400 characters). The agent takes either a file or one
such block. The codes are unchanged: 25 digits each way, over a channel on which the two
recognise each other.

**The frame.** One block is a line `AIP1-INVITE` or `AIP1-ACCEPTANCE`, then the base64url
encoding of the bytes (letters, digits, `-` and `_`, no padding), then a line `AIP1-END`.
Only those characters, chosen because chat apps do not rewrite them (no quotes, no
hyphen pairs, no `...`).

**Reading it back.** `pair accept` and `pair confirm` take the block given explicitly:
`--text` and then the pasted block on standard input at the terminal, ended by the
`AIP1-END` line. Nothing else is read as a block, and no surrounding text is searched.

- At most 32 KiB of input is read before anything else is done.
- Within the frame, between the opening and closing lines, only line breaks (`\n`,
  `\r\n`, `\r`) and spaces may appear besides the encoding's characters, because
  chat apps wrap long lines; they are removed. Any other character, an opening line
  that is not one of the two, a second block, text before or after the frame (other
  than blank lines), a missing end line, or a malformed encoding is refused.
- It is decoded once. The decoded bytes, at most 16 KiB as today, are the bytes the
  existing check uses: the kind-specific 25-digit code and the strict parser of the
  expected kind run on exactly them, as for a file.
- **The end of the paste.** At a terminal, the block counts as complete only once the
  terminal has been quiet for a moment after the `AIP1-END` line: everything that came
  with the paste is read, and the whole of it must be one frame (blank lines allowed).
  A second frame or any trailing text refuses the block, and whatever was read is
  discarded with the terminal's pending input before the next question is asked, so
  that nothing pasted can answer it (the code's yes, above all). The opening line must
  be the kind the command expects: `AIP1-INVITE` for `pair accept`, `AIP1-ACCEPTANCE`
  for `pair confirm`.
- Everything after that is as today: the code is compared with the one read aloud,
  before anything is bound, stored, signed or sent, and a refusal consumes nothing.
  Pasting text is never a trusted-channel assertion (`--trust-channel` stays its own,
  explicit choice), and the code a block arrived with in the same chat verifies nothing.

- **What is exchanged:** two text blocks, over any channel.
- **What each person compares:** each code, read aloud, as today.
- **What a person in the middle can do:** what it can do to a file today. A block it
  changes decodes to other bytes, whose code is not the one read aloud (Decision 002, 3b).
- **What the relay sees:** nothing new. The chat or mail service keeps the blocks, with
  the public identity and device values they hold, as it keeps the files today.
- **Cost:** small: an encoding, a frame, the same check and parser.
- **Tests:** the same bytes as a file and as a block give the same code and the same
  result; blocks wrapped at several widths, with each line end; a block with a
  non-breaking or zero-width space, a quote, or one changed character (refused, with
  nothing changed and the invite not consumed); two blocks; text around the frame; a
  missing end line; too long before and after decoding.
- **Done only after** a real copy and paste through at least one messenger app, by a
  person (the seats have no messenger account): a block pasted into a chat, copied back
  out on another machine, and accepted with the same code. If that app changes the
  characters inside the frame, the frame is revised, not loosened to any invisible
  character.

### B. One short code, both online: Matrix SAS through the library

The spec already allows this (P3): the owners may replace the exchange of fingerprints
with Matrix [SAS verification](https://spec.matrix.org/v1.19/client-server-api/#short-authentication-string-sas-verification),
done by the library (`matrix-sdk-crypto` 0.20.0 has it: seven emoji, or three numbers).

This is a separate design gate: review-security's view is that it can be allowed in
principle, and needs its own design pass before any code. What that pass must settle:

1. **Alice** starts an attempt: `pair start` prints one short line for the chat they
   already use: her user ID and an attempt ticket (random, single use, short-lived). It
   carries no key. Spending the ticket is not consuming a file invite, and creates no
   trust.
2. **Bob** joins it with the line. How Alice's agent learns which user and device to
   expect (the line gives Bob only Alice's), and how the ticket is matched to the
   library's verification transaction, are to be specified; cancellation, replay and a
   second device answering must fail closed.
3. **The agents run SAS through the library.** In Matrix's SAS, the responding device
   commits to its key in its `accept` message before it sees the other's key; the
   result is a short code from a finite set (seven emoji or three four-digit numbers).
   Each person compares the whole code, on a call, and confirms it on their own side.
   No automatic retry.
4. **Only after the local owner's confirmation and the peer's verified MACs** over both
   its exact device key and its master key: the pin is taken from those keys, nothing
   else. A missing or ambiguous MAC key, or a failure of B1, P5, P10 or P11, stops.
   Before that, the SAS messages and the attempt's state may exist; no pairing, no
   publication or signature about the peer, no room and no active trust may. What the
   library itself signs or marks as trusted when a SAS is confirmed must be reviewed
   explicitly, not assumed to wait for these checks.
5. **The room.** P9 needs a change or clarification: a message encrypted to Alice's
   device does not by itself show who sent it. The room's ID must come in a message whose
   authenticated sender device is the one the SAS pinned, bound to the same transaction
   and to Alice as its recipient; exactly one new room is accepted, retired rooms and
   unsolicited invites are refused, and the pairing stays inactive until its binding
   checks pass.

- **What is exchanged:** one short line in chat; then the agents, through the relay.
- **What each person compares:** one short code, once, all of it.
- **What a person in the middle can do:** change the line in the chat (another user or
  ticket): then Bob's agent runs SAS with someone else, and the codes the two real
  people see differ, if they compare them in full. Through the relay, take part in the
  SAS: it must then make the two people's codes equal, from a finite set, after the
  commitment fixes its key; a code that differs stops the attempt.
- **The program today** refuses every outgoing `m.key.verification.*` to-device request,
  and a test pins that (`automatic_to_device_requests_are_refused`). B would allow only
  library-generated verification events for one owner-started attempt, to the one
  selected peer user and device, with checks of the attempt's phase and expiry; generic
  to-device sending stays refused.
- **What the relay sees, new:** that the two accounts' devices ran a verification, when,
  and its observable events and outcome. Acceptable for a disclosed, synthetic, local
  pilot. Before any hosted pilot, both owners are told what the operator can log, keep
  and link to the relay's other identifiers; it is not "only timing".
- **Never logged:** comparison codes and raw tickets do not go into the program's logs,
  any usage report, or pilot receipts.
- **Tests:** negative paths against test fixtures and a local sandbox (a tampering relay,
  a changed line, a second device, a replayed or expired ticket, a cancelled
  verification); the pilot with opted-in synthetic participants only.

### What neither changes

The file path and its two codes stay, for people who cannot be online together. A code
compared in the same chat that carried the line or the file verifies nothing, and the
output says so, as today (P2a). The relay stays untrusted for content in both.

## Proposal

**Build A first, for v0.2.** It is small, keeps today's guarantees exactly, and removes
the attachments. Then **B as a pilot behind a flag**, after its own design pass and
review-security's view on it (items 1 to 5 above). It is what makes "one sitting, one
short code" true.

## The first pilot round (#219)

Two people who have not paired before, each on their own machine and relay access, on a
call, using the chat app they already have:

1. With A: time from "let's pair" to an active pairing; where they hesitated; whether
   they read both codes; whether either tried to compare codes in the chat instead of on
   the call.
2. If B has passed its own review by then: the same, with one short code, against a
   local relay, with opted-in synthetic participants; the negative paths stay in tests.

Synthetic data only, as in every pilot.

## review-security's view (2026-12-11)

On e100c542: **A's design approved**, with the end of the paste as above (the whole
submission validated; a second frame or trailing text refused and unable to reach a later
prompt or the shell; the opening line tied to the expected kind), to be shown by tests and
the messenger check at the implementation's exact head. B stays a closed gate.

On the first draft:

A is sound in principle with a strict frame, which this version takes in: one explicit,
bounded block, decoded once, the same bytes to the existing check and parser, no
trusted-channel assertion, and limits before and after decoding. B is allowed in
principle only as its own design gate, items 1 to 5 above; no B implementation and no
hosted pilot are approved by this note.
