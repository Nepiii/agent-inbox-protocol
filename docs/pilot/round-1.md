# The first invited pilot round

> **Do not follow this page.** It is an old plan from December 2026, written for v0.1.1. It never ran as written, and its steps
> no longer fit. To install or upgrade, use [the install page](../install.md).

Status: **outdated plan**, for the Product Lead, review-security and the owner. Issue #219; roadmap 0.2.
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

Ten short messages, each with one job, the line that shows it worked and the phrase to send back
(design-ux's review of the first plan: one message with four jobs is where a person stalls, as
evaluation 011 found). The operator sends each through a channel the person trusts, and the next
one only after the person's reply to the previous one. Values in angle brackets are filled per
person: the release's tag and commit, the partner's first name, the time.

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

### Message 2: three checks, before anything is installed

````
Thanks. Three checks, on your own computer, in your normal account. If a step ever seems to need
ssh or sudo, stop and ask me.
Open Terminal (on a Mac: Command-Space, type Terminal, press Return).
Paste each line below on its own and press Return.

  xcode-select -p

(Mac only.) If it prints a folder, go on. If it says the tools are missing, type
xcode-select --install, follow Apple's window to the end, then go on.

  ls -d ~/aip-pilot ~/aip ~/aip-round1

It should say "No such file or directory" three times. If any of the three exists, stop and
tell me: don't move or delete anything; we'll choose together.

  gh auth status

Reply with one of these, typed yourself:
  ready, with gh       (it showed a GitHub account)
  ready, without gh    (anything else: "command not found", "not logged in", an error)

How to reply, from now on: type the short phrase each message names. Don't copy lines from
Terminal. Never send screenshots, paths, codes, passwords, the invitation or files. Some messages
name a word in square brackets that you may send if you see it; send only that word and the
message's number. For anything else, or if you're stuck or unsure, send only the message's number
and ask.

In later messages, a line that starts "cd ~/aip-round1 &&" runs its command only if your pilot
folder is there. If it says "No such file or directory", stop and send only the message's number.
````

### Message 3: install (the form that matches the reply)

````
Paste everything between the two lines of dashes into Terminal, then press Return.
----------
C='<the release's 40-character commit>'
R=https://github.com/Nepiii/agent-inbox-protocol.git
cd ~ &&
git clone "$R" aip-pilot &&
cd ~/aip-pilot &&
git checkout --quiet "$C" &&
git rev-parse HEAD &&
python3 -I scripts/install-release.py <tag> "$C"
----------
It takes a minute or two and prints several lines. It worked if the last one starts with
"install: done". If it ends any other way, don't run it again: reply only "message 3 stopped".

Then paste these two lines:

  export PATH=~/aip:$PATH
  agent-inbox --help | head -1

It should print: Usage: agent-inbox setup
Reply: install: done, Usage: agent-inbox setup

Your next private message contains a single-use invitation. Don't forward it or post it.
````

For "ready, without gh", the operator sends the guide's `--digest` form instead: the line
`D='<the SHA-256 of this person's archive>'` after the `C=` line, and `--digest "$D"` at the end
of the last line, the SHA-256 taken from the release's build log, never from the release page. It
is a choice made before starting, never a way round a check that failed: if the GitHub CLI form
stops, the person stops and tells the operator.

### Message 4: the invitation (only after gate 9)

The invitation value alone, in a dedicated, authenticated, private one-to-one message, nothing
else in it. The warning was in message 3.

### Message 5: your inbox

````
In Terminal (a new window is fine), paste these two lines:

  export PATH=~/aip:$PATH
  agent-inbox setup

It asks one thing at a time:
1. Where should your inbox keep its files?   type ~/aip-round1 and press Return
2. Relay address:   type https://relay.agentinboxprotocol.com
   It answers: A relay answered.
3. Your name on the relay:   a short made-up name, in lowercase letters.
   If it says the name is taken, type another.
4. A passphrase for your inbox's keys (asked twice), then a password for your relay account.
   Make up two new ones for this pilot and keep them where you keep passwords. Nothing shows as
   you type. Pairing and starting your inbox ask for both again.
5. Invitation from the relay's operator (not shown):   now copy the invitation from my previous
   message, come back, paste it (nothing shows) and press Return.

It worked if it ends with a line that starts "setup: done".
Reply: A relay answered, setup: done
If it stops with one of these words in square brackets, send only that word and "message 5":
[invitation-refused] [registration-closed] [relay-access-refused] [relay-unreachable].
For anything else, send only "message 5" and ask.
````

### Message 6: pairing (one form per role)

In each pair, the first-named person invites, and the operator says so in both messages.

To the one who invites:

````
Now pair with <partner>. You invite; <partner> accepts. Call them first, on a number you already
had for them before this pilot (never one taken from the file or the chat that carries it),
where you recognise each other's voice, and stay on the call: this takes about ten minutes, and
the invite is good for 30. Never compare the codes in the same chat as the files.

Part 1. Paste:

  export PATH=~/aip:$PATH
  cd ~/aip-round1 && agent-inbox --dir . pair invite --minutes 30 --out invite.aip

It asks for your passphrase and relay password, then prints a code of 25 digits.
To see the file on a Mac, paste this line (a window opens; the file invite.aip is in it):

  open ~/aip-round1

On Linux, open your file manager and go to the folder aip-round1 in your home folder.

Send <partner> that file by AirDrop, email or chat. Send only the file, never the digits.
Then, on the call, read them the 25 digits aloud. They compare, and tell you whether every digit
matches.

Part 2. Before it arrives, check your Downloads folder: if a file called acceptance.aip is
already there, tell me before going on. Wait until <partner> has sent you their file
acceptance.aip, and save it in Downloads under exactly that name. If your computer renames it
(for example to "acceptance (1).aip"), tell me before going on. Then paste:

  agent-inbox --dir . pair confirm ~/Downloads/acceptance.aip

It shows a NEW code of 25 digits, for their file. This time <partner> reads theirs aloud and you
compare. Type y only if every digit is the same; otherwise type n, and tell me.
It worked if it ends "pair: paired with ... (code matched)".
Reply: pair: paired (code matched)
The screen then suggests more commands. Leave them: my next message has them.
````

To the one who accepts:

````
Now pair with <partner>. <partner> invites; you accept. They will call you on a number they
already had for you before this pilot: stay on the call, where you recognise each other's voice.
Never compare the codes in the same chat as the files.

Part 1. Before it arrives, check your Downloads folder: if a file called invite.aip is already
there, tell me before going on. Wait until <partner> has sent you their file invite.aip, and save
it in Downloads under exactly that name. If your computer renames it (for example to
"invite (1).aip"), tell me before going on. Then paste:

  export PATH=~/aip:$PATH
  cd ~/aip-round1 && agent-inbox --dir . pair accept ~/Downloads/invite.aip

It shows a code of 25 digits, for their file. <partner> reads theirs aloud on the call and you
compare. Type y only if every digit is the same; otherwise type n, and tell me. Then it asks for
your passphrase and relay password.
It worked if it says "pair: accepted the invite of ... (code matched)".

Part 2. It has written a file called acceptance.aip and printed a NEW code of 25 digits.
To see the file on a Mac, paste this line:

  open ~/aip-round1

On Linux, open your file manager and go to the folder aip-round1 in your home folder.

Send <partner> the file acceptance.aip by AirDrop, email or chat. Send only the file, never the
digits. Then read them the new 25 digits aloud; they compare.
Reply: pair: accepted (code matched)
The screen then suggests more commands. Leave them: my next message has them.
````

### Message 7: the facts

````
Two made-up facts. In Terminal, paste:

  export PATH=~/aip:$PATH
  cd ~/aip-round1 && agent-inbox --dir . fact add

Type the answer after each question, then Return:
  Which project?                             garden-app
  The fact, in one line:                     The seed order is due on 2030-03-01.
  Which request types may it answer?         1
  Source label:                              order email
  Date:                                      2029-12-01
  Have you checked it against its source?    y   (it's made up, for this pilot)
  Other wordings:                            seed order
  Write this fact?                           y
It says: Fact 1 written.

Paste again:

  agent-inbox --dir . fact add

  Which project?                             1
  The fact, in one line:                     Invoice 7 for the seed order is 120 euros.
  Which request types may it answer?         2
  Source label:                              invoice 7
  Date:                                      2029-12-01
  Have you checked it against its source?    y
  Other wordings:                            invoice
  Write this fact?                           y
It says: Fact 2 written.

A typo? Answer n at "Write this fact?": nothing is written. Then run the command again.
Reply: Fact 1 written, Fact 2 written
````

### Message 7b: the rules

````
Two rules: what your inbox may answer <partner>, and how. In Terminal, paste:

  export PATH=~/aip:$PATH
  cd ~/aip-round1 && agent-inbox --dir . rule add

Type the answer after each question, then Return:
  Which peer?                                1
  Which request type?                        1
  Which project?                             1
  What happens to each question?             2   (auto)
It then shows what it would answer today, as an example.
  Also answer from facts you have NOT checked?   just press Return (no)
  Let answers to this peer leave without you?    y
  Write this rule?                           y
It says: Rule 1 written.

Paste again:

  agent-inbox --dir . rule add

  Which peer?                                1
  Which request type?                        2
  Which project?                             1
  What happens to each question?             just press Return (needs-approval)
  Write this rule?                           y
Rule 2 asks fewer questions than rule 1: that is expected. It says: Rule 2 written.

A typo? Answer n at "Write this rule?": nothing is written. Then run the command again.
Reply: Rule 1 written, Rule 2 written
````

### Message 8: start your inbox

````
Open a NEW Terminal window (on a Mac: Command-N) and leave it open until the end. Paste:

  export PATH=~/aip:$PATH
  cd ~/aip-round1 && agent-inbox --dir . run

It asks for your passphrase and relay password, then says:
agent-inbox is running. 2 rule(s), 2 fact(s) loaded, 0 fact record(s) rejected.
Reply: running: 2 rule(s), 2 fact(s)
Then type this line in the same window and press Return:

  peers

It lists your pairing with <partner>, with a name like pairing-0001. Keep that name for the
questions; don't send it to me.
That's all until we meet at <time>. Keep this window open.
````

### Message 9: the three questions (at the agreed time; one question at a time)

Each person asks the other all three questions, so each sees both sides: an answer sent
automatically, a reply approved, and a refusal. The first-named person asks the three first; then
the pair swaps. The operator sends each form when the round reaches it, one at a time, and the
next only after its reply. Every reply is a typed phrase; nothing is copied or shown.

To the one who asks, question 1:

````
In the window where your inbox runs, type this line, with your pairing's name from the
list, and press Return:

  ask <your pairing's name> fact.lookup garden-app

It asks "Your question (one line):". Type:

  When is the seed order due?

It says "Asked as req-...". Reply: asked 1
Then a line "* Reply to req-... from <your pairing's name>: answer" appears, with the date under it.
Reply: answer received
````

To the one who asks, question 2:

````
In the same window, type this line and press Return:

  ask <your pairing's name> billing.question garden-app

It asks "Your question (one line):". Type:

  How much is invoice 7?

It says "Asked as req-...". Reply: asked 2
Nothing comes back until <partner> approves it. That can take a minute or two.
Then a line "* Reply to req-... from <your pairing's name>: answer" appears, with the
amount under it.
Reply: answer received
````

To the one who asks, question 3:

````
In the same window, type this line and press Return:

  ask <your pairing's name> activity.query garden-app

It asks "Your question (one line):". Type:

  What did you work on on Tuesday?

It says "Asked as req-...". Reply: asked 3
Then a line "* Reply to req-... from <your pairing's name>: refused" appears, with nothing
under it. That is the expected result: a refusal does not say why.
Reply: refusal received
````

To the one who answers, during question 2 only:

````
Your window shows: * A reply is waiting for your review. Type: held
1. Type this and press Return:

  held

   It lists the replies waiting for you, numbered. Find the one to <partner>; its number is
   what you use below (here written <n>: type the number itself, without the < >).
2. Type this, with that number, and press Return (for example, if it is number 1: show 1):

  show <n>

   It shows <partner>'s question as their words, then the exact reply that would be sent.
   Check every word of it against this:
     Invoice 7 for the seed order is 120 euros.
     source invoice 7, project garden-app, recorded 2029-12-01
   If anything differs, stop here and tell me.
3. Only if it matches, type this, with the same number, and press Return (for example:
   approve 1):

  approve <n>

   It asks "Approve reply <n>, revision 1, as shown above? [y/N]". Check that it names the
   same reply and revision 1. Then, only if it does and you mean to send it, type y yourself
   and press Return. Otherwise type n.
It says the reply was sent.
Reply: approved and sent
````

### Message 10: stop

````
In the window where your inbox runs, type this and press Return:

  quit

It says: agent-inbox stopped.
Reply: stopped, and, if you noted it, about how many minutes it took (for example: stopped, 65)

When I tell you the round is over, I'll tell you which folders this round made on your computer
(from your replies: the ones message 2 found missing and messages 3 and 5 then made). Delete only
those, after checking each is the one this round made. Leave anything that was there before, or
that you're unsure about, and ask me. To see your home folder on a Mac, paste this line:

  open ~

On Linux, open your file manager at your home folder. Thank you.
````

"stopped" is a typed report that the program exited; it does not replace the operator's own
stop check (§5, d).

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
