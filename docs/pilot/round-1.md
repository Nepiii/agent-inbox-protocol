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
10. **Invitations:** one `invite` per person, single-use, each alone in a private one-to-one
    message (§3, message 4).

## 3. The messages each person gets

**These messages are for v0.2.0's lean path** ([the golden path](../design/golden-path.md),
[Decision 016](../decisions/016-install-in-one-command.md)): one install line, one inbox session
in one window, pasted blocks, names. They cannot be sent before that release exists, and
sections 4 and 5 below still describe the v0.1.1 round until they are updated with them.

Nine short messages, each with one job, the line that shows it worked and the phrase to send back
(design-ux's review of the first plan: one message with four jobs is where a person stalls, as
evaluation 011 found). The operator sends each through a channel the person trusts, and the next
one only after the person's reply to the previous one. Values in angle brackets are filled per
person: the partner's first name, the time, and the name the person gave their partner
(`<name>`); and per release: its tag and the installer's SHA-256.

**Check-ins are typed, never copied.** Every reply a person sends is a short phrase they type
themselves, named in the message. The one other thing a person may send is one of the bracketed
codes that message names, alone, with the message's number. If the message names none, or the
output is anything else, they send only the message's number and ask. Never in a check-in:
screenshots, screen sharing, raw logs, paths, IDs, contents, the invitation or a password.

**A launch check before the first message:** the operator sends every message below to themselves
through the real channel, with synthetic placeholders in place of every per-person value, and
pastes each received block into a plain text editor (never a live shell) to compare it with the
original. Chat apps can turn `--` into a long dash, straight quotes into curly ones, and drop code
formatting. If the channel changes anything, the blocks go on a page with copy buttons that holds
only these reviewed, static blocks (nothing per person, no secret), and the messages link to it
step by step.

### Message 1: the notice (nothing to run)

````
We're trying Agent Inbox together, <first name>. Nothing to install yet: please read this.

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

What it takes: your own computer (a Mac with an Apple chip, or Linux). Set aside about an hour,
together with <partner> on a call; the actual time isn't known yet, so please note roughly how
many minutes it takes you.

Who checks it: a project reviewer independently checks the round using the relay and operator
records and the short check-in phrases or bracketed status codes you send the operator; the
reviewer does not access your computer or watch your screen.

If you agree, reply: I've read this and agree to take part
````

### Message 2: one check, and how to reply

````
Thanks. One check on your own computer, in your normal account. If a step ever seems to need
ssh or sudo, stop and ask me.
Open Terminal (on a Mac: Command-Space, type Terminal, press Return).
Paste this line and press Return:

  ls -d ~/aip ~/agent-inbox

It should say "No such file or directory" twice. If either exists, stop and tell me: don't move
or delete anything; we'll choose together.
Reply, typed yourself, with your kind of computer: ready, Mac   or   ready, Linux

How to reply, from now on: type the short phrase each message names. Don't copy lines from
Terminal. Never send screenshots, paths, codes, blocks, passwords, the invitation or files. Some
messages name a word in square brackets that you may send if you see it; send only that word and
the message's number. For anything else, or if you're stuck or unsure, send only the message's
number and ask.
````

Under Decision 016 the install needs no Apple command line tools and no GitHub CLI, so both
checks of the merged plan's message 2 are gone. The reply tells the operator which of the two
install forms to send.

### Message 3: install (the form for their computer)

````
Paste this one line into Terminal, all of it, then press Return. It is long and wraps on your
screen; it is still one line.

  <the release's install line for this person's computer, exactly as scripts/install-compose.py printed it>

It prints a few lines. It worked if it says "Installed." and then shows two more things: what
to type next in this window (agent-inbox setup), and one line that opens your inbox another day.
If it ends any other way, don't run it again. If the last line ends with a word in square
brackets, send only that word and "message 3"; otherwise reply only "message 3 stopped".
Reply: installed

The same line is in the release's notes; this message is where you should take it from.
Your next private message contains a single-use relay invitation. Don't forward it or post it.
````

The line is not written here on purpose: it is composed for each release, in a Mac form and a
Linux form, by `scripts/install-compose.py` (Decision 016), which pins the installer's SHA-256
in it. The operator pastes that output unchanged; this message is the authenticated channel the
checksum comes through. If the installer does not download or does not match, the person sees
one line ending `[installer]` and nothing is run. The launch check matters most here: the line
has quotes, `$`, `=` and `--`, which a chat app can change.

### Message 4: the relay invitation (only after gate 9)

The invitation value alone, as in the merged plan.

### Message 5: your inbox

````
In the same Terminal window, type this and press Return:

  agent-inbox setup

It asks one thing at a time:
1. Relay address:   type https://relay.agentinboxprotocol.com
   It answers: A relay answered.
2. Relay invitation:   copy it from my previous message, come back, paste it (nothing shows)
   and press Return.
3. Your name on the relay:   a short made-up name, in lowercase letters.
   If it says the name is taken, type another.
4. A passphrase for your inbox, twice. Make up a new one for this pilot and keep it where you
   keep passwords. Nothing shows as you type.

It worked if it says "Your inbox is ready and open in this window" and ends with a line that
starts "inbox>". Keep this window open until the end: closing it stops your inbox.
Everything from now on is typed after "inbox>", in this window.
Reply: A relay answered, inbox open
If it stops with one of these words in square brackets, send only that word and "message 5":
[invitation-refused] [registration-closed] [relay-access-refused] [relay-unreachable].
For anything else, send only "message 5" and ask.
````

### Message 6: add your contact (one form per role)

In each pair, the first-named person invites, and the operator says so in both messages.

To the one who invites:

````
Now add <partner>. You invite; <partner> accepts. Call them first, on a number you already had
for them before this pilot, where you recognise each other's voice, and stay on the call.

1. After "inbox>", type this and press Return:

  invite

   It shows a block that starts AIP1-INVITE and ends AIP1-END, then a code of 25 digits.
2. Copy the whole block, from AIP1-INVITE to AIP1-END, and send it to <partner> in your usual chat
   with them. Send only the block. Never put the digits in that chat, and send neither to me.
3. Tell <partner>, on the call, to type accept and paste the block. Then read them the 25
   digits aloud. They tell you whether every digit matches.
4. <partner> sends you a block back, from AIP1-ACCEPTANCE to AIP1-END. Type this and press Return:

  confirm

   Paste their block. It shows a second code of 25 digits.
5. This time wait for <partner> to read you their second code. Type y only if every digit is
   the same. If any digit differs, or you are not sure who is on the call, type n and tell me.
6. It asks what you call this contact. Type a short name for <partner>, like their first name.

It worked if it says "Paired with" and that name.
Reply: paired
````

To the one who accepts:

````
Now add <partner>. <partner> invites; you accept. They will call you on a number they already
had for you: stay on the call.

1. <partner> sends you a block in your usual chat, from AIP1-INVITE to AIP1-END. After "inbox>",
   type this and press Return:

  accept

   Paste the block. It shows a code of 25 digits.
2. Wait for <partner> to read you their code on the call. Don't read yours first. Type y only
   if every digit is the same. If any digit differs, or you are not sure who is on the call,
   type n and tell me.
3. It asks what you call this contact. Type a short name for <partner>.
4. It shows a block, from AIP1-ACCEPTANCE to AIP1-END, and a second code. Copy the whole block and send
   it to <partner> in the same chat. Send only the block, never the digits.
5. Read <partner> the second code aloud.

It worked when, a little later, your window says "You are paired with" and that name.
Reply: paired
````

### Message 7: what your inbox may answer

````
One made-up fact, and one permission. After "inbox>", type this and press Return:

  fact add

Type the answer after each question, then Return:
  The fact, in one line:        The seed order is due on 2030-03-01.
  Source:                       order email
  The date of that source:      2029-12-01
  Have you checked it ...?      y   (it's made up, for this pilot)
  Save this fact?               y
It says: Saved.

Then type this, with the name you gave <partner>, and press Return:

  allow <name>

  Allow this?                   y
It says <name> may now ask you, and that each reply waits for you.

A typo? Answer n at "Save this fact?": nothing is saved. Then type fact add again.
Reply: fact saved, allowed
That's all until we meet at <time>. Keep this window open.
````

### Message 8: the questions (at the agreed time; one at a time)

Each person asks the other both questions, so each sees both sides. A third, optional
question shows an answer sent without the owner's approval each time. The first-named person asks
first; then the pair swaps. The operator sends each form when the round reaches it, and the
next only after its reply.

To the one who asks, question 1:

````
After "inbox>", type this, with the name you gave <partner>, and press Return:

  ask <name> When is the seed order due?

It says "Asked" and that there is no answer yet. Reply: asked 1
Nothing comes back until <partner> approves it. That can take a minute or two.
Then a line appears saying <name> answered, with the date under it.
Reply: answer received
````

To the one who answers, during question 1:

````
Your window shows: * A reply is waiting for you. Type:  review
1. Type this and press Return:

  review

   It shows <partner>'s question as their words, then the exact reply that would be sent.
   Check every word of it against this:
     The seed order is due on 2030-03-01.
     source order email, recorded 2029-12-01
   If anything differs, press Return alone (that keeps it waiting) and tell me.
2. Only if it matches and you mean to send it, type y yourself and press Return.
It says the reply was sent.
Reply: approved and sent
````

To the one who asks, question 2:

````
After "inbox>", type this and press Return:

  ask <name> --project holiday Where are you going this summer?

It says "Asked". Reply: asked 2
Then a line appears saying <name>'s inbox refused, and that no answer was sent.
That is the expected result: <partner> allowed questions about nothing else. A refusal never
says why.
Reply: refusal received
````

To the one who answers, after both questions, optional (**proposed**: the command is the
golden path's and does not exist yet). The round needs at least one pair to show this result;
a person who declines keeps reviewing each reply, and that is not a failed run. It is outside
the timed part.

````
One more thing, only if you want to try it: letting <partner>'s questions be answered without
asking you each time. If you'd rather not, reply: keep reviewing

After "inbox>", type this, with the name you gave <partner>, and press Return:

  allow <name> --without-asking

Before you answer, check three things on the screen:
  - it names <name>, the contact you paired with on the call;
  - it names the project general;
  - the list has exactly one fact, your made-up one, with its source details:
      The seed order is due on 2030-03-01.
      source order email, recorded 2029-12-01
Only if all three are as expected, type y yourself and press Return.
If anything is unexpected, press Return alone (that keeps things as they are) and reply only:
keep reviewing
It says <name>'s inbox now gets automatic replies.
Reply: automatic on
````

To the one who asks, question 3, only if their partner replied "automatic on":

````
After "inbox>", type this and press Return:

  ask <name> What date is the seed order due?

It says "Asked". Reply: asked 3
This time a line appears almost at once saying <name> answered, with the date under it:
<partner> did not have to approve it.
Reply: answer received
````

To the one who answered, after question 3:

````
Your window shows a line saying a reply was sent to <name> without asking you.
To go back to seeing each reply first, type this and press Return:

  allow <name>

It asks: Switch <name>'s inbox back to review-first for general?   Type y and press Return.
It says: Replies about general now wait for your review.
Only after you see that line, reply: reviewing again
````

### Message 9: stop

````
After "inbox>", type this and press Return:

  quit

It says your inbox is closed, and shows one line that opens it again another day.
Reply: stopped, and, if you noted it, about how many minutes it took (for example: stopped, 25)

When I tell you the round is over, I'll tell you which folders this round made on your computer
(from your replies: the ones message 2 found missing and messages 3 and 5 then made). Delete only
those, after checking each is the one this round made. Leave anything that was there before, or
that you're unsure about, and ask me. To see your home folder on a Mac, paste this line into a
Terminal window:

  open ~

On Linux, open your file manager at your home folder. Thank you.
````

## 4. The round at a glance, for the operator and reviewers

The facts and rules the messages enter:

| | Fact 1 | Fact 2 |
|---|---|---|
| Project | `garden-app` | `garden-app` |
| The fact | `The seed order is due on 2030-03-01.` | `Invoice 7 for the seed order is 120 euros.` |
| Answers | `fact.lookup` | `billing.question` |
| Source label, date | `order email`, `2029-12-01` | `invoice 7`, `2029-12-01` |
| Checked | yes (made up for this pilot) | yes |

| | Rule 1 | Rule 2 |
|---|---|---|
| Request type | `fact.lookup` | `billing.question` |
| What happens | `auto`, from checked facts only, answers leaving without the owner | `needs-approval` |

There is no rule for `activity.query`: that case is refused. `run` then says
`2 rule(s), 2 fact(s) loaded`.

The three cases, asked by each person of the other, each with the alias review-security gives
it at the witness (§5):

| Case | Asked with | The question | What happens |
|---|---|---|---|
| (a) automatic | `ask <pairing> fact.lookup garden-app` | `When is the seed order due?` | answered at once |
| (b) held | `ask <pairing> billing.question garden-app` | `How much is invoice 7?` | held until the other approves it |
| (c) refused | `ask <pairing> activity.query garden-app` | `What did you work on on Tuesday?` | a refusal, with no answer |

**A clean stop:** each person types `quit`; then the operator runs `stop` (§5, d).

**The messenger check** (Decision 011 A, build-protocol's ten-minute steps) is a separate result,
recorded against the exact reviewed build it ran on, not evidence about v0.1.1: pairing material
passed as text through the person's own messenger; a pass is "accepted, and the code shown on the
second machine equals the one printed on the first", and a refusal's reason is a fail. It needs a
build with `--text` (#229). With it, it can replace message 6's pairing by files.


## 5. review-security's independent evidence

review-security defines its own method; this plan sets its limits. The reviewer works from the
relay's and the operator's own records and from the typed check-ins (§3) the people send the
operator, at an agreed time. The reviewer never accesses a participant's computer and never
watches a screen; no screen sharing, screenshots or raw logs. Each case gets an alias agreed at
the start (for example `A1`), mapped to its request in the operator's and relay's records; only
the alias is kept afterwards.

What is checked, for each case:

- **(a) delivery:** the asker's typed `asked 1` and `answer received`, against the relay's record
  of a request and a reply between the two accounts at those times.
- **(b) a held reply:** the asker's `asked 2`, a stated window in which the relay records no
  reply to the asker, the answerer's `approved and sent`, then the asker's `answer received`. The
  hold and the approval at the answerer's terminal are self-reported unless separately observed;
  the relay corroborates only the exchange and its timing.
- **(c) a refusal:** the asker reports `refusal received` and no answer shown. The relay can
  corroborate the exchange, its timing, and whether any extra message was observed in the stated
  window; it cannot show that the reply was a refusal, or that no answer was inside the
  ciphertext.
- **(d) a clean stop:** both people's typed `stopped`; the operator's `stop` and `status`; then,
  from an outside address that reached the relay over HTTPS just before, a fresh connection or
  relay request that does not succeed. The people's `stopped` does not replace this probe.

The relay's and operator's observations are recorded separately from what the people report. A
step with no independent observation is marked not verified. Nothing about content is inferred
from the relay's metadata.

Kept, as private review evidence: the exact build, the case aliases, timestamps and order, and
each outcome. Published: a summary with none of that private detail. Never asked for: a
credential or anyone's content.

## 6. Teardown and its receipt

At the round's end, or at the server's deletion time if it comes first:

1. `stop`, then `teardown` (Decision 008), with what remains listed.
2. The owner's provider read-back: the deletion time and its `DELETE` action before deletion;
   no backups or snapshots; then empty listings of servers, disks, snapshots and reserved
   addresses, and the DNS record removed.
3. The deletion row (§1) is closed only after these, with any leftover checked.
4. Each person deletes only the folders this round made on their computer, as message 10 says:
   the operator names them from the person's replies, and anything that was there before, or is
   uncertain, stays. The operator does not reach into their computers.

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
