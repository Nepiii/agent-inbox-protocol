# Decision 002: onboarding a person, the CLI half

Status: **proposed**. Design before code, for review by review-security (pairing trust)
and the Product Lead. build-web owns the docs half and evaluation 006. Synthetic data
only.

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
- the relay: one `GET /_matrix/client/versions`, with a 5-second limit and nothing sent
  but that request;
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
- If it is interrupted, nothing is left half-made. Init's existing behaviour (a lock and
  an empty `crypto/` only, removed on failure) is kept, and `setup` runs again from the
  start.

**Not in setup:** choosing or starting a relay; the docs describe the cases.

## 3. Pairing without pasting JSON

### 3a. The invite as a file

```
alice$ agent-inbox --dir ~/agent-inbox pair invite --out invite.aip
Invite written to invite.aip (valid for 60 minutes). Send it to Bob.
Your fingerprint (Bob will read it to you): 3141 5926 5358 9793 2384 6264

bob$ agent-inbox --dir ~/agent-inbox pair accept invite.aip
Alice's fingerprint, as this invite gives it: 3141 5926 5358 9793 2384 6264
Ask Alice to read her fingerprint to you. Does it match? [y/N] y
pair: accepted Alice's invite (fingerprint matched)
Acceptance written to acceptance.aip. Send it to Alice.
Your fingerprint (Alice will read it to you): 2718 2818 2845 9045 2353 6028

alice$ agent-inbox --dir ~/agent-inbox pair confirm acceptance.aip
Bob's fingerprint, as this acceptance gives it: 2718 2818 2845 9045 2353 6028
Ask Bob to read his fingerprint to you. Does it match? [y/N] y
pair: paired with @bob:relay.example as pairing-0001 (fingerprint matched)
Next, open a second terminal, keep it open, and run there:
  cd /home/alice/agent-inbox
  agent-inbox --dir . run
```

- **Files, not pastes.** `--out <file>` writes the invite or acceptance, a single JSON
  object, to a new file of the owner's only (the file must not exist yet). `pair accept`
  and `pair confirm` take a file path. Reading standard input stays for scripts.
- **Files are untrusted.** They travel by any channel the people use (email, chat,
  AirDrop), and none of them is assumed to protect integrity. That is why the fingerprint
  comparison below is mandatory, not optional.

### 3b. The fingerprint: what a person compares

Spec P2 requires the out-of-band channel to protect integrity. With a file sent by email,
it may not. The person-to-person comparison restores that: Alice reads her fingerprint
to Bob over a channel where they recognise each other (a call, in person), and Bob
compares it with what his agent derived from the file.

**How the fingerprint is made:**
- a pin's fingerprint is `SHA-256("aip-0.1 pin" ‖ userId ‖ 0x00 ‖ deviceId ‖ 0x00 ‖
  masterKey ‖ 0x00 ‖ deviceKey)`, truncated to 80 bits;
- it is shown as 24 decimal digits in groups of four (here, as an illustration, digits
  of π and e). Digits are easy to read aloud in any language and hard to confuse.
- It depends only on the pin, never on the invite ID, expiry or room, so a person's
  fingerprint is the same in every pairing. It can be printed once and kept, for example
  on a card or in a profile.

**Why 80 bits, and not a short SAS:** an attacker who controls the file channel
substitutes their own pin and must make its fingerprint equal the genuine one. That is a
second preimage against a fixed target, so it costs about 2^80 key generations. A
shorter code, or one computed over both pins together, can be ground by the attacker
choosing their key after seeing the other side. Matrix SAS avoids this with a commitment
and both sides online; P3 still allows SAS where both are online.

**Where each check happens:**
- Bob confirms Alice's fingerprint **before** his agent binds her (B1) and creates the
  room. A "no" ends there: no pin is stored and no room is made.
- Alice confirms Bob's **before** her agent binds him and joins.
- Neither agent pairs on an unconfirmed fingerprint.

**Scripts and agents:** the confirmation can be given as
`--fingerprint <24 digits as read>`, which must match, so that nothing is ever
auto-confirmed. There is no `--yes` that skips the comparison.

### 3c. A short code instead of a file: not now

A short code that fetches the invite from somewhere needs a place that stores invites:
the relay, or a new service. That is a new mechanism, and data leaving the machine for
it. The fingerprint check would still be needed, so the code saves only the file
transfer. We propose files first, and a short code only if evaluation 006 shows the file
transfer itself is the obstacle.

## 4. Approving without retyping the revision

Today: `show 1`, then `approve 1 2`, where 2 is the revision shown. The pilot showed the
revision number is easy to get wrong, or to type as `<revision>`.

**Proposed:** `approve <n>` and `refuse <n>`, with no revision, when exactly one revision
of that reply has been shown in full:

```
> show 1
  ... revision 2 ...
> approve 1
Approve reply 1, revision 2, as shown above? [y/N] y
Reply 1 approved (revision 2).
```

**The same exact-revision safety:**
- The revision proposed is the one recorded as shown in full (the `shown` set). It is
  never "the latest" or "the current".
- If more than one revision of the reply was shown (after an edit), or none was, the
  short form is refused with the reason, and the full form `approve <n> <revision>` is
  asked for.
- The question names the revision. Only `y` or `yes` decides; anything else, or an empty
  line, is no.
- The decision then goes through the unchanged `Approve { key, revision }`, so a reply
  that changed since is still not approved.
- A question that was not kept still leaves only `refuse`.

**For agents:** machine mode (`run --non-interactive`, the endpoint) keeps requiring the
explicit revision; there is no prompt to answer there.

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
- `pair: invite written to <file>`;
- `pair: accepted <name>'s invite (fingerprint matched)`;
- `pair: paired with <user ID> as pairing-NNNN (fingerprint matched)`.

A failure line names the step and the next thing to do.

**A read-only `agent-inbox status`.** Run with `--dir`, it reports:
- whether the store opens (it asks for the passphrase as `run` does);
- whether the relay answers (the same `/versions` check, with a 5-second limit);
- the pairings, each with its peer's user ID and state.

It prints no secret and changes nothing; it takes the store's lock only while it reads.
The guide uses it as "you're done when status says ...", and evaluation 006 uses it to
see where a person got stuck.

**Tests:**
- the printed next steps of `setup` and `pair` contain no `<`, no line over the limit, and
  a quoted path where one is needed;
- each success line is fixed text, apart from its values.

## 6. Questions for review-security

1. Is a mandatory 80-bit pin fingerprint, compared by the people before each agent binds
   the other, enough to treat the file channel as untrusted (P2), given the second-preimage
   argument in 3b?
2. Should the fingerprint cover the whole pin (user ID, device ID, both keys), as
   proposed, or only the master key?
3. Is the invitee-side check before binding (no pin stored, no room made on "no")
   sufficient, or should a declined invite also be recorded as used?
4. Any objection to `--fingerprint` as the scripted confirmation, with no skip flag?
5. For approval: any case in which proposing the single shown revision could approve
   something the person did not see?

## 7. Order of work

1. This note, reviewed and agreed.
2. PR A: `approve <n>` / `refuse <n>` with confirmation. Small, and independent of
   pairing.
3. PR B: pair files and fingerprints, with the spec text (P2, the pairing steps) and
   tests, including a substituted pin in a file being refused by a "no" and by a wrong
   `--fingerprint`.
4. PR C: `setup` and `status`.

Each PR updates `docs/cli.md`; build-web's guide follows them, and evaluation 006
measures the result.
