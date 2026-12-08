# Decision 002: onboarding a person, the CLI half

Status: **accepted and built.** It was reviewed by review-security (pairing trust) and
the Product Lead before any code, then built in #152 (PR A), #153 (PR B), #154 and #155
(PR C, split). Sections 1 to 7 are the design as agreed; section 8 lists where the built
program differs. The transcripts are illustrations: the exact printed text is in
`docs/cli.md` and the guide, which the tests keep in step with the program. build-web
owns the docs half and evaluation 006. Synthetic data only.

## 1. The problem

The #48 pilot was run by its owner, on his own Mac, from our docs. The protocol worked.
The steps did not:

- Long JSON invites copied from chat broke across lines.
- Pasting into a heredoc broke on leading spaces.
- A literal `<revision>` placeholder was typed as written.
- The SSH configuration had four placeholders for a case (gcloud IAP) none of our docs
  covered.

The owner's verdict: acceptable for a pilot, but onboarding must become easy for people.

**The goal** (from the onboarding row): a person sets up their inbox and pairs with a peer
in under 10 minutes:
- no hand-edited configuration;
- no long pastes;
- no placeholders to fill in;
- at each step they know what success looks like.

This note covers the three CLI changes. Reaching a remote relay (plain SSH, gcloud IAP,
Tailscale) is documentation and belongs to the docs half.

**What must not change:**
- Pairing stays an out-of-band check of public keys (spec section 4, P2): the person
  still compares something they can read.
- Approval stays consent to exactly the revision shown (8.5, A1).
- No data leaves the owner's machine that does not today.
- No new dependency handles keys, identity or transport.

## 2. `agent-inbox setup`: one question at a time

Today a person runs `init` with flags, then has to know to write rules and facts and to
run `run`. `setup` replaces the first steps with a guided conversation in the terminal.
`init` stays as it is, for scripts and agents.

```
$ agent-inbox setup
Where should your inbox keep its files? [~/agent-inbox]
Relay address (the one your relay or your tunnel gives you) [http://127.0.0.1:8008]
  Checking http://127.0.0.1:8008 ... a relay answered. (OK)
Your name on the relay (letters, digits, - and _) [alice]
  ...
Passphrase for your inbox's keys (not shown; you will need it each time):
Again, to check:
Password for your relay account (not shown):
  Creating your account and your keys ... done.
setup: done, inbox at /home/alice/agent-inbox
Next: invite someone to pair. Run these two lines:
  cd /home/alice/agent-inbox
  agent-inbox --dir . pair invite --out invite.aip
```

**Each answer is checked when it is given.** A wrong answer is asked again with the
reason; nothing is written until every answer is good:
- the directory: it is either absent, or empty and private. An existing inbox is never
  overwritten: setup stops and prints the exact command to use it (`status`), or to
  start fresh in a new directory;
- the relay: one `GET /_matrix/client/versions`, with a 5-second limit, under the
  existing literal-loopback policy: no redirect followed, no proxy, no credentials, and
  nothing sent but that request;
- the name: the same rules as `init --user`;
- the passphrase: entered twice, and equal.

**What setup does:**
- It calls the same code as `init`. Secrets go through the same `Secrets` path as today:
  hidden input, never arguments or files, and the environment variables still work for
  scripts.
- It ends with the next command, written out with the person's real directory, ready to
  copy as one line.
- It writes no rules or facts for the person. It says where they are (`rules.json`,
  `facts.json`) and that they start empty.
- If it is interrupted, nothing is left half-made **on this machine**. Init's existing
  local behaviour (a lock and an empty `crypto/` only, removed on failure) is kept.
  The relay account is another matter: `init` registers it before it publishes the
  identity and writes the configuration. So an interruption after registration can leave
  that account taken on the relay while the local directory is clean. PR C checks what
  `init` then does with the same name and password, and documents the recovery it
  proves (logging in to the reserved account, or choosing another name). It does not
  claim a relay rollback.

**Not in setup:** choosing or starting a relay; the docs describe the cases.

## 3. Pairing without pasting JSON

### 3a. The invite and the acceptance as files

```
alice$ cd /home/alice/agent-inbox
alice$ agent-inbox --dir . pair invite --out invite.aip
pair: invite written to /home/alice/agent-inbox/invite.aip (valid for 60 minutes)
Send that file to Bob. Then call him and read him this code:
  03141 59265 35897 93238 46264

bob$ cd /home/bob/agent-inbox
bob$ agent-inbox --dir . pair accept invite.aip
pair: no invite.aip in /home/bob/agent-inbox. Give its full path, for example:
  agent-inbox --dir . pair accept /home/bob/Downloads/invite.aip
bob$ agent-inbox --dir . pair accept /home/bob/Downloads/invite.aip
The code of this invite file: 03141 59265 35897 93238 46264
Ask Alice to read you the code her agent printed. Same digits? [y/N] y
pair: accepted Alice's invite (code matched)
pair: acceptance written to /home/bob/agent-inbox/acceptance.aip
Send that file to Alice. Then read her this code:
  02718 28182 84590 45235 36028
Next, open a second terminal, keep it open, and run there:
  cd /home/bob/agent-inbox
  agent-inbox --dir . run

alice$ agent-inbox --dir . pair confirm /home/alice/Downloads/acceptance.aip
The code of this acceptance file: 02718 28182 84590 45235 36028
Ask Bob to read you the code his agent printed. Same digits? [y/N] y
pair: paired with @bob:relay.example as pairing-0001 (code matched)
Next, open a second terminal, keep it open, and run there:
  cd /home/alice/agent-inbox
  agent-inbox --dir . run
```

(The digits are illustrations, of π and e.)

An invite that has expired (60 minutes by default) is refused with what to do:

```
pair: this invite expired at 2030-02-12 11:00 UTC. Ask Alice for a new one.
In her inbox folder, she runs:
  agent-inbox --dir . pair invite --out invite.aip
```

Bob's agent cannot know Alice's directory, so it names her inbox folder in words rather
than as a path; her own `setup` output gave her that folder's `cd` line.

- **Files, not pastes.** `--out <file>` writes the invite or acceptance to a new file of
  the owner's only; the file must not exist yet. The success line gives its absolute
  path, so that the person can find it to attach. `pair accept` and `pair confirm` take
  a file path, relative or absolute. A file that is not there is refused with the folder
  that was looked in and the full-path form of the command.
- **Files are untrusted.** They travel by any channel the people use (email, chat,
  AirDrop). None of these is assumed to protect integrity, which is why the comparison in
  3b is mandatory.

### 3b. The transaction code: what the people compare

Spec P2 requires the out-of-band channel to protect integrity. A file sent by email may
not. The comparison restores that.

**What the code covers:** the exact bytes of the file, not only the pin. The acceptance
carries the room ID that P9 binds, and the invite carries its invite ID and expiry. All of
it must be the sender's, so the code is taken over everything the receiver acts on:

- `code = first 80 bits of SHA-256("aip-0.1 pairing code\0" ‖ kind ‖ "\0" ‖ file bytes)`.
  `kind` is `invite` or `acceptance`. It separates the digest inputs of the two kinds,
  but equal truncated outputs remain possible: the receiver also enforces the expected
  kind when it parses, and never takes a matching code as proof of kind.
- The receiver reads the file once into a bounded buffer (at most 16 KiB). It computes
  the code over that buffer, then parses the same buffer: strictly, refusing repeated
  keys (5.1 L4) and anything but one JSON object of the right kind. So the bytes compared
  are the bytes acted on.

**How it is shown:**
- The first 10 bytes of the digest are read as one big-endian 80-bit integer. It is
  written as a fixed-width, 25-digit decimal number (2^80 − 1 has 25 digits), with
  leading zeros, in five groups of five.
- Accepted as an answer or as `--code`: exactly 25 ASCII digits, either all together or
  in the five groups of five separated by single spaces. Anything else is refused as
  malformed, not compared.
- Tests pin the conversion and the syntax with golden vectors, including values with
  leading zeros.

**Who compares what:**
- The sender's agent prints the code of the file it wrote, and the sender reads it aloud.
- The receiver's agent computes the code of the file it received, and the receiver
  compares the two.
- The reading happens over a channel on which they recognise each other: a call, or in
  person. A code inside the same file or message, or in an unauthenticated profile, does
  not count. The output says so in plain words.

**What it costs an attacker:** someone who controls the file channel and changes
anything in the file must make the 80 bits of its digest equal to the code the genuine
sender reads out. That target is fixed before the attacker can see it, and printed from a
file the attacker does not control. So it is a comparison of 80 digest bits against a
fixed target. P3 still allows Matrix SAS where both people are online.

**Before and after the "yes":**
- Bob's agent binds nothing until Bob answers yes: no pin is stored, no room is made, and
  nothing is signed. A "no", an empty line, end of input or a wrong `--code` changes
  nothing.
- Alice's agent does nothing with an acceptance before Alice's yes. Above all, a
  declined or mismatched acceptance **does not consume Alice's invite**, so a forged or
  mistyped file cannot block a later genuine one. The invite stays single-use: it is
  consumed only by the acceptance that is confirmed.
- After the yes, every existing check runs at that moment, not when the file was read:
  the expiry, single use, a fresh room (P9) and binding (B1).
- Declining does not prevent the same file from being presented again, and the note
  makes no such claim.
- The no-effects guarantee covers a decline or mismatch **before** the pairing begins.
  It is not a promise that a failure after the yes (for example, the relay failing while
  the room is made) rolls back an invite already consumed. Those failures keep today's
  behaviour, and the person pairs again with a new invite.

**An optional, separate display:** a stable fingerprint of a person's whole pin, the
same in every pairing, may be shown by `status` for people who want to keep one. It is
never a substitute for the transaction code.

### 3c. Automation and standard input (the lead's decision, 2026-12-06)

A person at a terminal always compares the code aloud; that path has no flag.

When no owner terminal answers the prompt (standard input, or `--non-interactive`), the
command requires exactly one of these two, and refuses without one:

- **`--code <25 digits>`.** It is compared exactly as a typed answer is. It means
  something only when the code came **from the expected sender over a channel that
  authenticates that sender and protects integrity, independently of the file's
  channel**. Merely a different channel is not enough. A code taken from the sender's
  agent over the same channel as the file verifies nothing, and the docs say so plainly,
  so that it never reads as security it does not give.
- **`--trust-channel`.** This is an assertion by whoever runs the command that the
  file's channel itself already authenticates the expected sender and protects integrity
  (P2), as all pairing did before this decision. The CLI verifies nothing for it. The
  success line states that basis, `(trusted channel, no code compared)`, and never says
  a code matched.

There is no default and no fallback. Neither flag is accepted on the owner-terminal
path, where the code is always compared aloud.

**Tests:** both flags together, neither flag, each flag alone, and each flag on the
interactive route (refused). This is a breaking change before 1.0, and it is accepted. The same PR
updates evaluation 004's harness and the two-machines guide.

### 3d. A short code instead of a file: not now

A short code that fetches the invite from somewhere needs a place that stores invites:
the relay, or a new service. That is a new mechanism, and data leaving the machine for
it. The transaction code would still be needed, so a short code saves only the file
transfer. We propose files first, and a short code only if evaluation 006 shows the file
transfer itself is the obstacle.

## 4. Approving without retyping the revision

Today: `show 1`, then `approve 1 2`, where 2 is the revision shown. The pilot showed the
revision number is easy to get wrong, or to type as `<revision>`.

**Proposed:** `approve <n>` and `refuse <n>` with no revision, when exactly one eligible
revision of that reply is currently recorded as shown in full:

```
> show 1
  ... revision 2 ...
> approve 1
Approve reply 1, revision 2, as shown above? [y/N] y
Reply 1 approved (revision 2).
```

**The same exact-revision safety:**
- **What is captured, and when.** At the prompt, the CLI captures the reply's stable key
  (not the listing number), the shown revision and the operation (approve or refuse).
  The yes acts on exactly that; the listing number is never looked up again.
- **Where the prompt and answer happen.** The prompt must have been written to the
  owner's terminal, and the answer comes from the owner's terminal only.
- **Rechecked at the yes.** The shown record must still allow it, and the held reply
  must still be at that revision; otherwise nothing is decided and the reason is shown.
  An approval still needs its question to have been shown (A1); refusal does not.
- **What counts as no.** Only `y` or `yes` decides. No, an empty line or end of input
  cancels and decides nothing.
- **When the short form is refused.** If no eligible shown revision is recorded, the
  short form is refused with the reason and the full form `approve <n> <revision>` is
  asked for. The CLI records only the latest shown revision of a reply, so this says "the
  one eligible revision currently recorded as shown", not every revision ever shown.
- **The decision itself** goes through the unchanged `Approve { key, revision }` and
  `Decline { key, revision }`.
- **Machine mode.** `run --non-interactive` and the endpoint have no prompt, so they keep
  requiring the explicit revision. A "yes" from the machine side never decides.

**Tests:**
- the listing changes between the prompt and the yes;
- the item expires, is invalidated or goes stale meanwhile;
- the display was incomplete, or the prompt could not be written;
- a yes arrives from the machine side;
- end of input at the prompt.

## 5. Copy-safe output, stable success lines, and `status`

These come from the guide's needs (build-web), so that a person never edits or guesses.

**Every command printed for a person to run next:**
- is complete, with real values (the absolute directory, the file name), and never an
  `<angle>` placeholder;
- has each path shell-quoted when it needs quoting (spaces, quotes);
- is one command per line, at most about 70 characters. When an absolute path would make
  a line longer, the output gives a `cd` line with the absolute path first and then the
  command with `--dir .`. Every block that uses `--dir .` starts with its own `cd` line,
  including the block for a new terminal, so that no command depends on where an earlier
  one was typed. (No `AGENT_INBOX_DIR` variable: an export does not reach a new terminal
  either, and it would be one more hidden input.);
- says so when it needs a second terminal that stays open (`run`).

**Each step ends with one stable success line** that the guide can quote word for word:
- `setup: done, inbox at <the real path>`;
- `pair: invite written to <absolute path>`;
- `pair: accepted <name>'s invite (code matched)`;
- `pair: acceptance written to <absolute path>`;
- `pair: paired with <user ID> as pairing-NNNN (code matched)`;
- with `--trust-channel`, `(trusted channel, no code compared)` in place of
  `(code matched)`.

A failure line names the step and the next thing to do.

**A read-only `agent-inbox status`.** Run with `--dir`, it reports:
- whether the store opens (it asks for the passphrase as `run` does);
- whether the relay answers (the same `/versions` check, with a 5-second limit);
- the pairings, each with its peer's user ID and state.

It prints no secret and changes nothing. It takes the store's lock only while it reads,
and it does not reuse the normal store opening as is: that opening's start-up cleanup
deletes due ciphertext, so `status` opens the store without it.

```
$ cd /home/alice/agent-inbox
$ agent-inbox --dir . status
Passphrase for your inbox's keys (not shown):
status: inbox at /home/alice/agent-inbox opens (user @alice:relay.example)
status: relay at http://127.0.0.1:8008 answers
status: 1 pairing
  pairing-0001  @bob:relay.example  active
```

"You're done when `status` shows your pairing as `active`." A suspended pairing shows
`suspended` and the agent's reason. A relay that does not answer shows
`status: relay at ... does not answer`, followed by what to check.
The guide uses it as "you're done when status says ...", and evaluation 006 uses it to
see where a person got stuck.

**Tests:**
- the printed next steps of `setup` and `pair` contain no `<`, no line over the limit, and
  a quoted path where one is needed;
- each success line is fixed text, apart from its values.

## 6. Review-security's view (2026-12-06), and what changed

The first draft proposed a pin-only fingerprint. Review-security's answers:

1. **Untrusted file transfer: go, with conditions.** It is acceptable with a mandatory
   authenticator compared over an independently authenticated channel. A pin-only
   fingerprint is not enough: the acceptance's room ID (P9) and the invite's ID and
   expiry lie outside it. Now 3b: a code over the exact file bytes, with the buffer
   compared being the buffer acted on.
2. **The encoding.** 80 bits need 25 decimal digits, not 24, at a fixed width with
   leading zeros and golden vectors. The security claim is a fixed-target comparison of
   80 digest bits. Now 3b.
3. **Declining.** A decline or mismatch must change nothing and must not consume the
   invite. Live prerequisites are checked at the yes. Input is bounded and ambiguous JSON
   refused. The tests cover a wrong code, a changed room, a changed invite ID, a changed
   expiry and a substituted pin, each with no side effects. Now 3b and 7.
4. **`--code`.** It is fine only as an expected code from the operator or trusted
   automation. It is not proof that a person took part. Standard input takes the same
   comparison, with no unverified route under the "mandatory" claim. Now 3c, settled
   by the lead: `--code` from another channel, or an explicit `--trust-channel`.
5. **The approval shorthand: go,** if the prompt captures the stable key, the exact
   shown revision and the operation, answers come from the owner's terminal only, the
   state is rechecked at the yes, and no or end of input cancels. Now 4.

For the setup PR:
- The relay check uses the existing literal-loopback policy, follows no redirect, uses
  no proxy and sends no credentials.
- Every value inserted into a printed command is quoted, and terminal control characters
  are shown inert.

## 7. Order of work

1. This note, reviewed and agreed.
2. PR A: `approve <n>` / `refuse <n>` with confirmation. Small, and independent of
   pairing.
3. PR B: pair files and the transaction code, with the spec text (P2, the pairing steps)
   and tests, including standard input refused without `--code` or `--trust-channel`,
   with evaluation 004's harness and the two-machines guide updated in the same PR. Each
   case must leave no side effect (no pin, no room, no signature, and the
   invite not consumed): a wrong code, a "no", end of input, a changed room ID, a changed
   invite ID, a changed expiry and a substituted pin. Golden vectors fix the code's
   encoding.
4. PR C: `setup` and `status`.

Each PR updates `docs/cli.md`; build-web's guide follows them, and evaluation 006
measures the result.

## 8. As built

- **PR A (#152):** `approve <n>` and `refuse <n>`, as in section 4.
- **PR B (#153):** pair files and the 25-digit transaction code, with `--code` and
  `--trust-channel`, as in 3a to 3c, with golden vectors. One success line differs from
  section 5. Accepting names the pairing, as confirming does:
  `pair: accepted the invite of <user ID> as pairing-NNNN (code matched)`.
- **PR C** was split into two:
  - **#154, `status`.** It differs from section 5: it asks no secret and does not open the
    store. It reads the inbox's `config.json` and `state.json` (the pairings and their
    states; public pins only, no secret), takes no lock, and asks the relay for
    `/versions`. So it cannot report whether the store opens; a wrong passphrase shows
    when `run` starts.
  - **#155, `setup`.** As in section 2, with one more request to the relay, which
    section 2 did not list. For each name that passes the syntax check, setup asks the
    relay whether it is free (`register/available`) before anything is registered: one
    unauthenticated request with a 5-second limit, under the same loopback, no-redirect,
    no-proxy policy, with no credential. So every name tried reaches the relay, including
    names that are never registered. When the relay gives no clear answer (an older
    relay, or no answer in time), setup tells the person the name was not checked and
    leaves it to registration, which refuses a taken name. Its next step suggests
    `pair invite --minutes 30` (time to send the file and make the call); the default
    expiry stays 60 minutes.
- Evaluation 006 (build-web) followed the guide's steps 3 to 5 against #155 with no
  retries, in a synthetic run with two inboxes on one machine. That run did not exercise
  the build, a real tunnel or a call between two people. Its wording notes are a separate
  follow-up.
