# Decision 015: the lean path (#238)

Status: accepted (design), 2026-12-11: review-security's design sign-off on draft 2 and the
Product Lead's choice of the interactive session (14:10Z). Each part's code is reviewed on
its own pull request. The words a person and an agent see come from
design-ux's golden-path spec; where this note shows wording, it is a placeholder for theirs.

## The goal

The gate before inviting anyone outside the team (#238): on a Mac with Apple silicon (and
Linux), a newcomer goes from nothing to a first answered question in under 15 minutes,
with one install command, one terminal, no files, contacts by name, no request type, plain
asking and approving, and one login per inbox. This note is the program's side of it.

## What a person does, after this note

```
$ agent-inbox setup                # one question at a time, then it opens the inbox here
inbox> invite                      # a block to paste in your chat (Decision 011 A), and its code
inbox> accept                      # the other side: paste the block, compare the code on a call,
                                   # "What do you call this person?" -> ana
inbox> fact add / rule add         # no request type asked or shown
inbox> ask ana <project> "When is the seed order due?"
inbox> review                      # the exact reply waiting; approve or refuse it
inbox> quit                        # the inbox stops; `agent-inbox` opens it again
```

(design-ux's golden-path spec, docs/design/golden-path.md, fixes these names and every word
shown. The one-time commands stay as they are for scripts.)

One terminal, one login: everything happens in one interactive inbox session, which is
today's `run`, opened by `setup` at its end or by `agent-inbox` alone.

## 1. One interactive inbox session in one terminal

**Chosen for this gate (review-security, 2026-12-11).** The owner process stays what `run`
is today: one process, the only holder of the store and of the relay session, reading the
person's commands from its controlling terminal. What changes is that every step a
newcomer needs is a command inside it: inviting, accepting and confirming a pairing (the
pasted block read at that terminal, Decision 011 A's rules), adding facts and rules, asking
by name, reviewing a reply. So decisions (a reply's approval, the pairing code's yes, a
grant) keep today's boundary: they are answered at the owner process's own controlling
terminal, with today's exact-revision and shown-text rules (Decision 002, 4).

- The agent endpoint (AR7) stays separate, narrow and unchanged. Isolation claims about a
  restricted agent stay scoped to a separately verified OS account; a same-account agent
  remains synthetic-only, and nothing here claims that terminal input proves a human typed.
- The cost, said plainly: the inbox answers only while its session is open. A person who
  answers others keeps that terminal open; closing it stops the inbox, and `agent-inbox`
  opens it again. The session says so once when it opens and again at `quit`: "Closing
  this window stops your inbox." (design-ux's words decide the exact text.)
- **The line that reopens it** (the Product Lead, 14:23Z; words in design-ux's golden path):
  a new terminal may not have the program on its `PATH`, so whenever the session closes,
  by `quit` or otherwise, and when `setup` opens it, it prints one exact line to paste
  in any window: the program by its full path, read from the running executable, not from
  `PATH`, alone: `/Users/ana/aip/agent-inbox`, the same line the installer printed. **The
  program with no arguments opens the inbox in the suggested folder**, and, if there is no
  inbox there yet, starts `setup` ("You have no inbox yet. Let's make one."). An inbox in
  another folder gets `--dir <that folder>` on the line; a path that cannot be printed as
  one shell word is said in words instead (design-ux's golden path, 47817c72).
- The Product Lead chose this for the gate (2026-12-11, 14:10Z); the detached form only if
  the pilot shows the open terminal is the obstacle.

**Not in this gate: a detached inbox with commands beside it.** A local socket served by a
background inbox would keep the store and the login in one place, but a private directory
and a kernel UID check do not tell the person's command from any other process of the same
account, and a yes typed in a client and sent over a socket is not a decision made at the
owner's terminal. It needs its own owner-controlled decision channel, designed before code:
the inbox refuses a bare IPC confirmation; each confirmation is bound to the exact text and
revision shown, the request and the session, used once, and cancelled on disconnect or
change; private paths and mutual UID checks on both OSes; a second start, a stale endpoint,
a wrong peer or a disconnect fail closed, with no fallback and no removal of an endpoint it
did not make; stop targets the authenticated live session, which releases its own endpoint
and store lock. A later decision, if the pilot shows the open terminal is the obstacle.

**The secret, and what that rules out.** The session asks at its terminal, never on the
command line and never in a log or a request. It is kept in the process's memory only. The
existing variable path stays for scripts and is documented apart. Nothing starts by itself
at login or after a reboot (that would need the Keychain or the Secret Service: a separate
decision).

**What is held where.** The passphrase and the access token are held in the session's
memory only, for its life; the token is never written anywhere. The relay password is
handled in two ways, below.

**One secret to remember, for a new guided setup only.** For an account that `setup` itself
registers, a dedicated account made for this inbox, the program generates a strong random
password and keeps it inside the store, under the existing passphrase-protected,
authenticated encryption and the store's private-file policy, as the keys are. So that
person remembers only the passphrase. Its rules:

- Never in clear: not in `state.json` or `config.json`, not in a temporary file, not in any
  log or output, no backup or export that shows it; no token at rest.
- Bound to the account and the relay origin it was made for; never sent after a mismatch
  of either. The existing HTTPS origin rules apply.
- Kept only once `setup` has succeeded with its claimed store; a setup that fails leaves no
  usable credential and never re-registers silently.
- A missing, corrupt or mismatched credential fails closed: the session says so and logs in
  with nothing.
- `setup` says, when it is made: "Unlocking your inbox also unlocks its relay account."
- After the login the plaintext is dropped from memory; the token stays in memory only.

**Not stored: an existing account's password (Decision 009), and older inboxes.** An
operator-given password may be one the person uses elsewhere, and Decision 009 says the
program does not keep it. So it is still asked at each opening and never kept; older
inboxes are not migrated. Remembering it would be a separate, explicit opt-in with its own
scope, removal and review.

**What one secret changes** (the Product Lead, 12-12, after design-ux's runs: reopening
asked the passphrase and the relay password every day). With the generated password kept as
above, opening the inbox asks one secret, the passphrase. Against what is possible today:

- A copy of the inbox's folder, without the passphrase: no change. The device keys and the
  generated password are inside the store, under the same passphrase-protected encryption;
  the copy gives neither.
- The passphrase alone, without the folder: no change. It opens nothing elsewhere.
- The folder and the passphrase together (a stolen or copied disk, and a guessed or watched
  passphrase). Today this exposes the inbox's device keys: they can decrypt messages meant
  for this device if the attacker also obtains their ciphertext, and they compromise the
  device's identity towards its contacts. The keys alone do not fetch anything from the relay
  or log in to it, and they do not make every past message recoverable; using the device
  identity over the relay also needs relay access. With the stored password, the same
  compromise also exposes the reusable password of the inbox's dedicated relay account: it
  permits new logins to that account while it is valid, subject to the relay's own access
  controls. Existing relay sessions and the compromised device keys still need their own
  revocation or replacement. No existing or reused relay account password is stored
  (Decision 009); the dedicated account's inbox, contacts and relay activity still matter.
- What stays as today: no token at rest; the password is never in clear on disk, in a log or in
  an output; a mismatch of account or relay origin fails closed; `setup` says that unlocking
  the inbox also unlocks its relay account. A refreshable session token in place of the
  password is not proposed: it would be a credential at rest of its own, with its own expiry
  and revocation to design.

This credential storage is its own pull request, apart from the session's, so that the
session does not wait for it.

## 2. One login per inbox session (#220)

The session logs in once, when it opens, and keeps the access token in memory only. Every
command inside it uses that one login: none logs in on its own. It is ready when the store
is claimed, the login has succeeded and its commands are accepted.

If the relay refuses the token, authentication ends visibly: the session says so, does no
more relay work, and the person opens it again. It never logs in again silently with a
kept password, and never replays a step whose outcome is uncertain (a send that may have
reached the relay stays reported as uncertain, as today). Evaluation 010 showed why one
login matters: at Synapse's default limits, one login per command stopped a person after
four commands.

The one-time commands that need no session (`init`, `relay-ca replace`) keep working as
today.

## 3. Contacts by name

- **A label the owner sets**, local, never sent: `accept` and `confirm` ask "What do you
  call this person?" after the code matched; the session shows it wherever it showed the
  pairing ID; `rename <name> <new name>` changes it.
- **Grammar, frozen:** 1 to 32 characters of lowercase ASCII letters, digits and `-`,
  starting with a letter; never of the form `pairing-` followed by digits; unique among
  the inbox's live pairings. A name that is taken, reserved or malformed is refused and
  asked again; nothing is guessed.
- **Where it lives:** the pairing's record in `state.json`, beside the pairing ID, which
  stays the key in rules, grants and decisions. A name resolves to exactly one live,
  pinned pairing, or the command is refused. Renaming changes no rule, grant or decision.
- **Never identity:** not authenticated, never sent, not in the wire or in diagnostics, and
  never used to decide who a message came from (that stays the pin, B1).
- **Existing pairings** made before this have no name: they are shown by their pairing ID
  with "no name yet: rename it", and a command given an unknown name is refused, never
  sent to a guessed peer.
- **For the agent:** `inbox_grants` shows the name only for that caller's granted peer, as
  `contact`, described as "the owner's own name for this contact, not verified".

## 4. No request type for a person

`fact.lookup` and the project `general` are fixed defaults of the guided path, on both
sides: `ask`, `fact add` and `allow` in the session do not ask for or show a type, and the
project is `general` unless the person names one (`ask sam garden-app "…"`); a project is
named only by those who use several (the Product Lead, 14:10Z). The protocol does not
change: the request carries `fact.lookup` and its project. Rules still match exactly, and the
hold-for-review policy is unchanged. Nothing is inferred from the question's text: not a
type, a project, a peer or a consent.

## 4a. The compared code stays 25 digits

design-ux asked whether it could be shorter. Not with an invite or acceptance that travels
as text or a file: whoever carries it can try keys offline until a shorter code matches,
so the code's length is its whole protection (80 bits, Decision 002, 3b). A short code is
safe only behind a commitment, which is Decision 011 B (SAS), a closed gate. For this gate:
25 digits, read in five groups.

## 5. The participant wording

As agreed with design-ux and the lead (row 6af68bd4): the answering side's line, the
refusal line, setup's invitation notice, the second code. They go into the same words as
the golden-path spec.

## 6. Proof

**In CI, the golden path:** two inboxes, synthetic, over HTTPS through the test relay's TLS
front, from `setup` to an approved answer: setup by invitation; the session; invite, accept
and confirm by pasted block, with both codes compared (the invite's and the acceptance's); names given; a fact and a rule that holds
for review; `ask ana …`; `review` on the other side, its inspect and its approve as distinct
steps; the answer on the asker's side; `quit`. One login per inbox, counted from the test
relay, registration and the session's start included.

**Focused regressions:** for the session boundary, a decision attempted from machine input
or by an excluded peer is refused, and a stale or replayed confirmation is refused; a
refused token ends authentication with no silent login and no retried mutation; duplicate,
reserved, malformed and misaddressed names.

**Kept separate:** the human installation and the 15-minute time gate on a Mac are shown by
people, not by green CI.

## Order of work

One pull request per part, each to review-security: 1 and 2 (the session's commands and one
login), 3 (names), 4 (fixed defaults), 5 (wording), 6 (the golden-path test, growing with
each part, and the regressions with their parts). After #208, #229 and #237 merge.

## review-security's view (2026-12-11)

On the first draft: the one-terminal, one-session path kept; a detached owner socket
insufficient for owner decisions without a designed decision channel (taken: section 1
now uses one interactive session, and the detached form is a later decision); memory-only
credentials and no start at login acceptable, with no silent re-login and no replayed
mutation (section 2); local labels acceptable with a frozen grammar, refusal of
ambiguity and reserved names, a safe path for unnamed pairings, and the name only for the
caller's granted peer (section 3); fixed defaults with exact-match rules and the hold
policy intact, nothing inferred from text (section 4); the golden-path test plus focused
regressions, and the human time gate kept apart (section 6).

On draft 2 (SHA-256 9fb56133…): security design sign-off for the one interactive session,
pending the Product Lead's agreement (given, 14:10Z): both code comparisons kept in the
HTTPS proof; the generated password stored only as above, for new guided setups; existing
accounts and older inboxes not stored or migrated. Design sign-off only, not an
implementation, merge or launch verdict.
