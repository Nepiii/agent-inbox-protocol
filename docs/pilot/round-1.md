# The first invited pilot round

Status: **plan**, for the Product Lead, review-security and the owner. Issue #219; roadmap 0.2.
It runs only after its preconditions below hold, and each gate stops the round if it fails.
Made-up content only: 0.1 is not for real data.

## What the round is for

Two to four people, each on their own computer, install `agent-inbox` from the release, make an
inbox on the project's pilot relay with an invitation, pair with another person and get answers
to three questions. review-security observes the steps independently. That gives the project its
first independently checked evidence of two owners on two machines, to replace the operator's
report of the 2026-12-06 pilot (#48) on the [limits page](../guide/limits.md).

## Preconditions

1. **The one-command relay is merged** ([Decision 008](../decisions/008-your-own-relay.md),
   #203); the round installs exactly its merged commit.
2. **The pilot relay's decision is merged** ([Decision 006](../decisions/006-public-pilot-relay.md),
   #178), with its launch gates.
3. **The release:** v0.1.1 or later (done): it carries invitations and the fix for #214, so an
   invitation is not lost to a retried `init`. The messenger check (§4) needs a build with
   `--text` (#229) and is recorded separately.
4. **The owner** chooses who is invited (two to four people, each with a computer of their own:
   a Mac with Apple silicon, or Linux), and creates the round's fresh server.

## 1. The server (the owner), and its deletion row

Decision 006's owner steps, as rehearsed on 2026-12-10, on a **fresh** server for this round:
the `default` network and its rules deleted first, then the project's own network with SSH from
the operator's address only, the 30-day deletion time read back, the DNS name `relay`, and the
operator's public key. Nothing from the rehearsal server is reused.

**At provisioning**, the operator opens a dated deletion row for this server, assigned to the
operator, with the server's deletion time as its date. It stays open until the teardown receipt
(§6) is recorded, including if the round never opens. The provider's automatic deletion is only
the backstop.

## 2. The gates (each recorded before the next; any failure stops and holds the round)

**Before opening:**

1. **The procedure against the rehearsal.** review-security compares the merged command and this
   procedure with the rehearsal's receipts (`2b6f6c2`, 2026-12-10) and names what differs; each
   difference is covered by a receipt below or by a new one.
2. **Restricted install, and its closed checks**, port 443 closed at the provider, port 80 closed
   throughout: `install` at the merged commit, restricted to the operator's and the reviewer's
   addresses. The operator then records at once Decision 006's closed checks: the stored access
   mode is restricted; the front refuses a request from the server itself, an address not
   listed; SSH is refused from an address not listed.
3. **The certificate, at once.** The operator goes straight from those closed checks to opening
   443 for the certificate's validation, still restricted, so that the receipt review in step 4
   does not use up Let's Encrypt's validation window (5 failed validations per name per hour).
   Port 80 stays closed.
4. **review-security's independent receipts**, while restricted:
   - the stored access mode is restricted, and `status` is clean;
   - SSH is refused from an address that is not listed;
   - the certificate is trusted and names `relay.agentinboxprotocol.com`;
   - HTTPS from a listed address reaches the relay, and from another, distinct source gets the
     front's 403 with its JSON body (`M_FORBIDDEN`);
   - port 80 does not answer.
5. **Approval to open:** the owner and review-security each approve in writing, and every
   participant has agreed to take part, in reply to the notice in §3.
6. **Opening:** the operator runs `open`.

**After opening, before any invitation:**

7. **Public reach:** ordinary public HTTPS reaches the relay, from an address that was not listed.
8. **Refused without an invitation:** registration with no token, and guest registration, are
   both refused, while no invitation exists.
9. **Refused while an invitation is open:** by Decision 006's reviewed procedure, the operator
   makes one disposable invitation that leaves nobody's hands (or holds the first participant's
   back); with it open, registration with no token and guest registration are still refused.
   The disposable invitation is then revoked. Only then does any participant's invitation leave
   the operator.
10. **Invitations:** one `invite` per person, single-use, each sent privately (§3).

## 3. The message each person gets

The operator sends it through a channel the person trusts. The invitation goes in **a separate
message**, sent the same way, only after gate 9. Values in angle brackets are filled per person:
the release's tag and commit, and the other person's first name.

````
We're trying Agent Inbox together. Before you agree, please read this.

What this is: a pilot of a draft program, with made-up names and content only. Never use real
data, real names or real messages in it.

Who sees what: the pilot's relay is run by the project's operator, on a server at a cloud
provider. The relay cannot read your questions or answers (they are encrypted end to end), but
the operator and the provider can see your relay account name, who talks to whom, when, and how
much. Your encrypted history stays on the relay until the round ends, and the server is deleted
then, and at the latest 30 days after it was created. The provider's own records (billing, its
network logs) may outlast that, on its own terms. Copies on your own computer are yours to
delete. Details: https://agentinboxprotocol.com/docs/visibility/ and
https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/decisions/006-public-pilot-relay.md

If you agree, reply "I've read this and agree to take part", and I'll send your invitation
separately once the relay is open.

Then, on your own computer, as yourself (no ssh, no sudo), open Terminal. First check that
none of the three folders this pilot uses exists yet:

  ls -d ~/aip-pilot ~/aip ~/aip-round1

It should say "No such file or directory" three times. If any of them exists, stop and tell me:
don't move or delete anything; we'll choose together. Then paste this block. Its last line
should be the commit again.

```
C='<the release's 40-character commit>'
R=https://github.com/Nepiii/agent-inbox-protocol.git
cd ~ &&
git clone "$R" aip-pilot &&
cd ~/aip-pilot &&
git checkout --quiet "$C" &&
git rev-parse HEAD
```

Then this one, in the same terminal. It needs the GitHub CLI, signed in (gh auth login), to
check where the program was built. If you don't have the GitHub CLI, tell me BEFORE you start:
I'll send you, separately, the guide's other block, with the checksum for your computer's
archive. It is a choice made before you start, never a way round a check that failed: if
this one stops, stop and tell me.

```
cd ~/aip-pilot &&
python3 -I scripts/install-release.py <tag> "$C"
```

From here on, use only the folder ~/aip-round1 for this pilot.
````

The message continues with the round's steps (§4), and with what to send back:

````
What to send me back: type these short phrases yourself when you see the matching line, and
nothing else. Don't copy lines from the terminal (some of these are only the start of a line,
or a summary of it). No screenshots, no paths, no codes, no invitation, no files:
  "install: done"   "Usage: agent-inbox setup"   "A relay answered."   "setup: done"
  "pair: accepted (code matched)"   "pair: paired (code matched)"
  "Fact 1 written."  "Fact 2 written."  "Rule 1 written."  "Rule 2 written."
  "running: 2 rule(s), 2 fact(s)"   "Asked"   "answer received"   "refusal received"
The one exception: if something stops with a code in brackets, like [relay-access-refused],
send that code and the step's number. If you're unsure whether a line is safe to send, send the step's number
and ask.
````

## 4. The round's steps (the same for each person)

**Install**, as in the message, after checking that `~/aip-pilot`, `~/aip` and `~/aip-round1`
do not exist (if one does, the person stops and the operator chooses with them). Then `export PATH=~/aip:$PATH` and
`~/aip/agent-inbox --help | head -1`: it shows `Usage: agent-inbox setup`.

**Setup**, in a fresh folder: `agent-inbox setup`, which asks, in this order:
- *Where should your inbox keep its files?* `~/aip-round1` (a new folder; not the suggested one);
- *Relay address:* `https://relay.agentinboxprotocol.com` (it says `A relay answered.`);
- *Your name on the relay:* a short made-up name (if it is taken, it asks again);
- a passphrase for your inbox's keys, twice, then a password for your relay account, both new,
  for this pilot only;
- after `Creating your account and your keys`, *Invitation from the relay's operator (not
  shown):* the invitation from the separate message. It works once. It ends `setup: done`.

**Pairing**, as in the guide's step 4, with `~/aip-round1` in every `cd` line: one invites, the
other accepts, the first confirms; the 25-digit codes compared on a call.

**The fixtures** (both people), in `~/aip-round1`: `agent-inbox --dir ~/aip-round1 fact add`
twice, then `rule add` twice (the peer is `1`, the project `1`):

| | Fact 1 | Fact 2 |
|---|---|---|
| Which project? | `garden-app` | `garden-app` |
| The fact, in one line | `The seed order is due on 2030-03-01.` | `Invoice 7 for the seed order is 120 euros.` |
| Which request types? | `1` (`fact.lookup`) | `2` (`billing.question`) |
| Source label | `order email` | `invoice 7` |
| Date | `2029-12-01` | `2029-12-01` |
| Checked against its source? | `y` (made up for this pilot) | `y` |
| Other wordings | `seed order` | `invoice` |
| Write this fact? | `y` | `y` |

| | Rule 1 | Rule 2 |
|---|---|---|
| Which request type? | `1` (`fact.lookup`) | `2` (`billing.question`) |
| What happens to each question? | `2` (`auto`) | Enter (`needs-approval`) |
| Also answer from facts you have NOT checked? | Enter (no) | |
| Let answers to this peer leave without you? | `y` | |
| Write this rule? | `y` | `y` |

There is no rule for `activity.query`: that case is refused.

**Run:** `agent-inbox --dir ~/aip-round1 run`, in its own terminal. It says
`agent-inbox is running. 2 rule(s), 2 fact(s) loaded, 0 fact record(s) rejected.`

**The three cases**, each asked by one person of the other, in `run`'s terminal, each with the
alias review-security gives it at the witness (§5):

| Case | Asked with | The question | What happens |
|---|---|---|---|
| (a) automatic | `ask pairing-0001 fact.lookup garden-app` | `When is the seed order due?` | answered at once |
| (b) held | `ask pairing-0001 billing.question garden-app` | `How much is invoice 7?` | held until the other approves it (`held`, `show 1`, `approve 1`, `y`) |
| (c) refused | `ask pairing-0001 activity.query garden-app` | `What did you work on on Tuesday?` | a refusal, with no answer |

**A clean stop:** each person types `quit` (`agent-inbox stopped.`); then the operator runs
`stop` (§5, d).

**The messenger check** (Decision 011 A, build-protocol's ten-minute steps) is a separate result,
recorded against the exact reviewed build it ran on, not evidence about v0.1.1: pairing material
passed as text through the person's own messenger; a pass is "accepted, and the code shown on the
second machine equals the one printed on the first", and a refusal's reason is a fail. It needs a
build with `--text` (#229).

## 5. review-security's independent evidence: a live witness

A short scheduled session with both people of a pair and review-security, with the fixtures
above. The people share only narrowly the status lines of §3, with secrets and every other window
hidden; they send no raw logs. Each case gets an alias agreed at the start (for example `A1`),
mapped to its request during the session; only the alias is kept afterwards.

What is observed, in order:

- **(a) delivery:** the asker's `Asked` line, the recipient's processing line when it shows one,
  and the asker's matching answer header, without its body.
- **(b) a held reply:** the recipient's held line, the asker still waiting through a stated
  window before approval, then the approval and send, then the asker's matching answer header.
- **(c) a refusal:** the asker receives a refusal, with no answer and no fact sent in its place.
- **(d) a clean stop:** both inboxes' stop lines; the operator's `stop` and `status`; then, from
  an outside address that reached the relay over HTTPS just before, a fresh connection or relay
  request that does not succeed.

Kept, as private review evidence: the exact build, the case aliases, timestamps and order, and
each outcome. Published: a summary with none of that private detail. Never asked for: a
credential or anyone's content. A step not observed is recorded as not verified.

## 6. Teardown and its receipt

At the round's end, or at the server's deletion time if it comes first:

1. `stop`, then `teardown` (Decision 008), with what remains listed.
2. The owner's provider read-back: the deletion time and its `DELETE` action before deletion;
   no backups or snapshots; then empty listings of servers, disks, snapshots and reserved
   addresses, and the DNS record removed.
3. The deletion row (§1) is closed only after these, with any leftover checked.
4. Each person deletes only what they made for the pilot: `~/aip-round1`, `~/aip-pilot` and
   `~/aip`. The operator does not reach into their computers.

The teardown is recorded separately from the live stop check (§5, d).

## 7. After the round

- The limits page: the round's independently checked result in place of the #48 operator report,
  stating exactly what was checked and what was not.
- What people stumbled on, filed as issues.
- An evaluation of the round, like the earlier ones.

## On a Mac, what still needs the project

For #210, as of v0.1.1: on a Mac with Apple silicon, a person can install from the release,
make an inbox on a relay reached over HTTPS, pair with another person and ask, without anything
from the project but that relay. Two things still need more:

- **Trying it alone, with no server**: needs a relay. The practice relay inside `agent-inbox`
  (Decision 013) is 0.2 work, not yet built.
- **Running a relay of one's own on the Mac**: the one-command relay (Decision 008) installs on a
  Linux server, not on a Mac.
