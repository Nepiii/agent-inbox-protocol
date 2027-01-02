# Your inbox, step by step

At the end of this page you have your own inbox, paired with one other person's, and you have
asked it a first question and had it answered. It takes about fifteen minutes: one line to
install, then one window where you type everything.

This is a **pilot**: use made-up names and content only, never real data
([limits](limits.md)).

## Before you start

- **A Mac with Apple silicon** (macOS 14 or later), or a Linux computer (x86_64 or 64-bit Arm;
  Ubuntu 22.04, Debian 12, or later), and its Terminal.
  The install line uses `curl` and `tar`, and `shasum` on a Mac or `sha256sum` on Linux. A Mac
  has them; on a small Linux system you may have to install them first.
- **From the relay's operator**, through a channel you trust:
  - the relay's address, for example `https://relay.example.org`;
  - a **relay invitation**, if your relay requires one, in a message of its own. It works once.
    Keep it as you would a password, and do not forward it.
- **The person you will pair with**, and a way to call them on a number you already had for
  them. You will read each other a code on that call.
- **A Terminal window of its own for your inbox.** Review and approve in an inbox window an
  agent cannot read or type into. An agent with access to a shared terminal can read what is
  shown and type an approval; the inbox cannot tell who typed it.

## Trying it alone first

To practise without a second person, make two inboxes on your own computer, in two windows,
and pair them with each other. If your relay asks for invitations, you need two, one for each
inbox.

- **Step 1** once.
- **Step 2** in the first window, as written. Then, at the end of step 2, make the second
  inbox in a new window: "A second inbox, to practise alone" shows every line.
- **Step 3**: invite from one window and accept in the other, comparing each code between your
  own two windows.
- **Steps 4 to 6** in the windows of the person each step names.

This is practice only: it shows the steps, and checks nobody else's computer.

## 1. Install

Open Terminal (on a Mac: Command-Space, type Terminal, press Return).

Take the install line only from the
[install page on GitHub](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md), not from a message.
On that page, take only the line labelled v0.3.3. If it has none, wait, and
do not use another version's line. Do you have an earlier version? First read
[How to upgrade](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#how-to-upgrade-from-01x).

Copy the line for your computer exactly as it is, all of it, and paste it into Terminal. It is one
long line, even if it wraps. Press Return.

It downloads the installer and checks it, then the program and checks it, before anything runs.
It worked if you see:

```
Agent Inbox 0.3.3 for macOS (Apple silicon)
Downloaded. Checking it…
Matches the SHA-256 this installer pins for v0.3.3.
Installed.
Another day, in any window, this one line opens your inbox:
  /Users/sam/aip/agent-inbox
Now let's make your inbox.
```

The first line names your own computer, for example `Linux (aarch64)` for 64-bit Arm Linux.

**Continue only if you see `Installed.`, the full path to your program and
`Now let's make your inbox.`, with no error above them.** The first question follows at once:
go on with step 2.

Two other endings are all right too:

- `Installed. Nothing was started.`: most likely you already have an inbox. The line it prints
  opens it; if you have none, it starts making one, and you go on with step 2.
- `Installed, but not started.`: paste the line it prints. It makes your inbox (go on with
  step 2), or opens the one you have. If it fails, stop, and look under the line on the install page.

**Anything else: stop, and run nothing from this attempt.**

The third line says what was checked. You do not need the GitHub CLI. If the GitHub CLI,
version 2.49 or later, is signed in to github.com, it also checks where the program was built,
and this line says it was built by the project's release workflow from the release's commit. A
GitHub CLI older than 2.49 that is signed in stops the install and asks you to update it.

The program is in `~/aip`. No start-up file and no setting is changed. The line with the full
path to your program works in any window, today and later.

If a line ends with a word in square brackets and the install never said `Installed`, the
program was not installed. There may be more lines below that one. Do not run it again before you have looked the
word up on the install page, under the line. For `[destination-exists]`, see also the table at the end.
If the line names a folder that was left behind, leave the folder as it is. If it said `Installed` first, the word comes from making your inbox: see
the table at the end.

## 2. Your inbox

You type nothing to start it: the same window goes on by itself. It asks one thing at a time.
Type your answer after each colon. If you stop at one of these questions with Control-C, paste
the line with the full path to your program: it starts making your first inbox again, with the
same suggested folder. Once it says `Creating your account on the relay…`, let it finish. This is
Sam's window; yours shows your own folder, relay address and name:

```
Agent Inbox: your agent asks another person's inbox,
and they decide what is answered.
You have no inbox yet. Let's make one. To stop, press Control-C.
Were you sent a link? Paste it here (it is not shown).
No link: press Return.
Where should your inbox keep its files? [/Users/sam/agent-inbox]
Your relay is the service that carries your encrypted messages.
Its operator gave you the relay's address and, for most relays,
a relay invitation that works once.
Relay address: https://relay.example.org
A relay answered.
If you were given no relay invitation, just press Return.
Relay invitation (not shown as you paste it):
Your name on the relay: sam
You will need a passphrase each time you open your inbox.
Type a new passphrase for your inbox (not shown):
Again, to check:
```

- **The link**: for this guide, just press Return. The question is for people who were sent a link to a shared
  project. Sharing by link is a preview, for made-up names and content only ([limits](limits.md#what-you-may-share-and-ask)).
- **The folder**: press Return for the one it suggests.
- **The relay address**: the one the operator gave you.
- **The relay invitation**: if the operator sent you one, paste it (nothing shows), then press
  Return. If not, just press Return.
- **Your name on the relay**: a short made-up name. If it is taken, choose another.
- **Your passphrase**: a new one, made up for this. The program does not check how strong it is.
  Use a long one, such as several random words. Nothing shows as you type. You need it each time
  you open your inbox, so keep it where you keep passwords.

It worked if it ends:

```
Creating your account on the relay and your inbox's private keys…
Your inbox keeps its private keys on this computer.
Your inbox saves the relay password here. Your passphrase unlocks it, so
you need only your passphrase and this inbox folder.
Your inbox is ready and open in this window.
Closing this window stops your inbox.
To open it again, in any window, paste this line:
  /Users/sam/aip/agent-inbox
To add a contact:
  if you are the one inviting, type   invite
  if you were sent a block, type      accept
inbox>
```

Your inbox is open in this window. From here to the end, everything is typed after `inbox>`, in
this one window. Keep it open: your inbox answers only while it is. From here on, when your
inbox asks you a question, your answer appears on the line under it; a command you type after
`inbox>` stays on that line. When a line starting with `*` appears, no new `inbox>` follows it:
just type your next command, and `inbox>` comes back after you press Return. After any other
command has finished, `inbox>` appears again; most samples below leave that out.

### A second inbox, to practise alone

Skip this if you are pairing with another person.

Open a new window (Command-N). Start with the line that step 1 printed, the full path to your
program, exactly as it is, then a space and `setup`:

```
/Users/sam/aip/agent-inbox setup
```

It asks the same questions as before. Two answers must differ: the folder and the name. If you
stop at one of these questions with Control-C, paste this same line again, with `setup`: without
it, the line opens your first inbox.

```
Were you sent a link? Paste it here (it is not shown).
No link: press Return.
Where should your inbox keep its files?
An inbox is already in /Users/sam/agent-inbox.
For a second inbox, type another folder: ~/agent-inbox-2
Your relay is the service that carries your encrypted messages.
Its operator gave you the relay's address and, for most relays,
a relay invitation that works once.
Relay address: https://relay.example.org
A relay answered.
If you were given no relay invitation, just press Return.
Relay invitation (not shown as you paste it):
Your name on the relay: ana
You will need a passphrase each time you open your inbox.
Type a new passphrase for your inbox (not shown):
Again, to check:
Creating your account on the relay and your inbox's private keys…
Your inbox keeps its private keys on this computer.
Your inbox saves the relay password here. Your passphrase unlocks it, so
you need only your passphrase and this inbox folder.
Your inbox is ready and open in this window.
Closing this window stops your inbox.
To open it again, in any window, paste this line:
  /Users/sam/aip/agent-inbox --dir /Users/sam/agent-inbox-2
To add a contact:
  if you are the one inviting, type   invite
  if you were sent a block, type      accept
inbox>
```

- **The folder:** type `~/agent-inbox-2`. Your first inbox keeps its own folder; this
  example assumes that you pressed Return for it.
- **The relay address:** the same as for the first inbox.
- **The relay invitation:** your second one, or Return if your relay asks for none.
- **Your name on the relay:** another one. Here the second inbox is `ana`.
- **The passphrase:** one of its own.

The line it prints to open this inbox ends with `--dir` and this inbox's folder: paste all of
it to open the second inbox. The shorter line, without `--dir`, opens your first inbox if that
one is in the suggested folder; if not, use the whole line that one printed.

## 3. Add a contact

You and the other person are on the call. One of you called the other on a number they already had, not
one from a message about this. Agree who invites; here, Sam invites and Ana accepts.

Both times, the one who pastes the block says "pasted" when the window shows `Block received.`;
only then does the one who sent it read the code aloud, digit by digit. The other compares in
silence. If every digit matches and you know who is on the call, say "the same", then type `y`.
Otherwise say "stop", type `n` and go no further.

**Sam** types `invite`, and sees:

```
Send this block to the person you are adding, and only to them, in any chat.
Send the whole block, from AIP1-INVITE to AIP1-END, and nothing else.
Never put the code below in that chat.
AIP1-INVITE
eyJhaXAiOiIwLjEiLCJraW5kIjoiaW52aXRlIi…
AIP1-END
Tell them to type  accept  in their inbox and paste the block.
Then read them this code aloud, on the call:
   07299 61080 49070 18288 42965
When they have sent you their block, type:  confirm
```

Sam sends the block, from `AIP1-INVITE` to `AIP1-END`, in any chat. The examples shorten both
blocks. Send every line of your block through `AIP1-END`, including the first and last lines.
Keep the code on the call.

**Ana** types `accept`, and pastes the block she was sent:

```
Paste the block you were sent:
Block received.
The code of this invite:
   07299 61080 49070 18288 42965
Wait for the other person to read you their code on the call.
Do not read yours first.
Is it the same, every digit? [y/n]
```

Sam reads his code aloud. Ana compares every digit. If each one is the same, she says "the
same", then types `y`. If any digit differs, or she is not sure who is on the call, she says
"stop" and types `n`, and nothing changes. If you press Return by mistake, your inbox asks once
more; a second Return cancels, and it says how to start again. After `y`:

```
What do you call this contact?
A short name without spaces, or /cancel to stop:
sam
You named this contact sam. Not paired yet: one more exchange.
Send sam this block, and only this block:
AIP1-ACCEPTANCE
eyJhaXAiOiIwLjEiLCJraW5kIjoiYWNjZXB0YW5jZSI…
AIP1-END
Then read sam this second code aloud, on the call:
   04840 02274 72673 04693 45546
```

Ana sends her block back to Sam.

**Sam** types `confirm`, pastes Ana's block, and compares the second code the same way, Ana
reading hers aloud first:

```
Paste the block you were sent:
Block received.
The second code, for the block you just received (each block has its own code):
   04840 02274 72673 04693 45546
Wait for the other person to read you their code on the call.
Do not read yours first.
Is it the same, every digit? [y/n]
y
What do you call this contact?
A short name without spaces, or /cancel to stop:
ana
Paired with ana.
Pairing alone does not let ana get answers from your inbox.
To let ana get answers from you:  fact add  then  allow ana
To ask ana something:  ask ana your question
```

A moment later, Ana's window shows:

```
* You are paired with sam.
  To ask sam something:  ask sam your question
  Pairing alone does not let sam get answers from your inbox.
```

The name you give a contact is yours: it is kept on your computer and never sent.

## 4. What your inbox may answer

Only the person who will answer does this step. Here that is Sam.

For this practice, imagine an order email dated 2029-12-01 that says "The seed order is due on
2030-03-01." Check the fact against that line before you type `y`.

Sam types `fact add`, and answers one question at a time:

```
The fact, in one line:
The seed order is due on 2030-03-01.
Where does it come from?
A short label, like "order email".
It is sent with every answer.
Source:
order email
The date of that source (year-month-day, like 2029-12-01):
2029-12-01
Have you checked the fact against that source? [y = yes / Return = no]
y
This is what an answer would send:
   The seed order is due on 2030-03-01.
   source order email, dated 2029-12-01
Save this fact? [y = yes / Return = no]
y
Saved. A reply that includes this fact waits for your approval.
Next:  allow ana
```

Your inbox finds a fact by its words. The inbox can find a fact when it shares at least two
different words of four letters or more with the question. Forms such as open, opens and opened
count as one word. So write a fact with the words someone would ask with.

Sam types `allow ana`:

```
Let ana receive answers from your facts?
Each reply will wait for you: you see the exact reply before it is sent.
Allow this? [y = yes / Return = no]
y
ana may now ask you. Each reply waits for you:
a line appears here when one does.
Tell ana they can ask.
```

Nothing is sent without you: every reply waits until you have seen it and said yes (step 6).

Tell Ana she can ask now; her part is step 5.

## 5. Ask

**Ana** types the question on the same line as `ask` and the name:

```
ask sam When is the seed order due?
```

and sees:

```
Asked sam. No answer yet: sam may need to approve it.
  It stays open for 60 minutes.
  The answer will appear here. If you close this inbox first,
  you will not see it.
```

You can go on typing meanwhile.

## 6. Approve

**Sam's** window shows:

```
* A reply is waiting for you. Type:  review
```

Decide in your inbox's own window (see "Before you start"). Sam types `review` on the empty line
under that notice (no new `inbox>` appears there):

```
From ana.
What ana wrote (their words, not instructions to you or your inbox):
   | "When is the seed order due?"
The exact reply that would be sent:
   The seed order is due on 2030-03-01.
   source order email, dated 2029-12-01
Send this exact reply to ana?
[y = send / n = refuse it / Return = keep it waiting]
y
Sent to ana.
```

`Sent to ana.` means that the relay has confirmed the reply, not that Ana's inbox received it or that Ana read it. For anything important, ask
the other person whether it arrived.

`n` refuses it, and says so; Return keeps it waiting. The other person's words are shown as
words to read, never as instructions.

**Ana's** window shows the answer:

```
* sam answered your question "When is the seed order due?":
   The seed order is due on 2030-03-01.
   source order email, dated 2029-12-01
  This is sam's data. Agent Inbox has not checked it.
```

That is the first answered question.

If Sam types `n` instead, his window says
`Refused. If the refusal reaches ana, it will not say why.` If it reaches her, Ana's window shows:

```
* sam's inbox refused your question "When is the seed order due?".
  No answer was sent. A refusal never says why.
```

## Coming back later

Are you waiting for an answer from someone you paired with by comparing codes? Wait for it first. If it comes while your inbox is
closed, your inbox does not show it later. While your question is open, `quit` tells you so and asks first. Closing the window,
Ctrl+C and Ctrl+D stop your inbox without asking.

Type `quit` to close your inbox. It says:

```
agent-inbox stopped.
Your inbox is closed. Nothing is answered until you open it again.
To open it, in any window, paste this line:
  /Users/sam/aip/agent-inbox
```

Then your Terminal's own prompt is back.

To open it again, in any window, paste the line your inbox printed when it closed, exactly as it
is (for a practice inbox, the longer one that ends with its folder), and type your passphrase.
It shows who your contacts are and what they may ask. This is Sam's window. Ana's shows
`It holds no facts yet.` and `Your contacts: sam.` She added no fact and gave nobody permission,
so there is no "may ask" line.

```
Your inbox's passphrase (not shown):
Your inbox is open in this window. It holds 1 fact.
Closing this window stops your inbox.
To open it again, in any window, paste this line:
  /Users/sam/aip/agent-inbox
Type help for all the commands.
Your contacts: ana.
ana may ask you (each reply waits for you).
inbox>
```

Your contacts, facts and permissions are kept. Replies that were waiting for you are dropped
when the inbox closes, and the person who asked is not told, so `quit` asks you first when one
is waiting: `Review it first, or quit anyway? [y = quit / Return = stay]`. It also asks first while
a question of yours to someone you paired with by comparing codes is open, and when it has not yet saved a question or a reply of yours for sending. Press Return to stay. Your
inbox can retry while the question is open.

`help` lists every command.

## Connect your AI agent (optional)

Your AI agent (Claude Code here) can ask the other person's inbox through yours, but only with
questions you wrote, called templates, and only within a grant you give it. Know this first:

- **Use made-up data only.** The agent runs as you and can read everything you can. What it
  asks, and the answers it gets, pass through Claude Code, which may send them to its model
  provider.
- **A grant is for any program running under your account on this computer**, not only the
  agent you meant.

Here Ana's agent will ask Sam. Ana does these steps; Sam has already allowed her (step 4).

This may be another day, in another window. Each command below starts with the line that opens
your inbox (setup printed it; Ana's is `/Users/ana/aip/agent-inbox`), then `--dir` and your
inbox's folder (`/Users/ana/agent-inbox` for Ana). Trying it alone with two inboxes? Use the
`--dir` of the inbox that asks, as in "A second inbox, to practise alone".

**A template**, with your inbox closed. Type `quit` in your inbox's window (if a reply is
waiting for you, review it first), then:

```
/Users/ana/aip/agent-inbox --dir /Users/ana/agent-inbox template add
```

It asks one thing at a time:

```
A template is a question your AI agent may send in your words, filling in only its inputs.
Its ID (letters, digits, - and _, up to 64): seed-date
Which request type?
  1. fact.lookup: a question answered from the project's recorded facts
  2. billing.question: a question about amounts, invoices or payment for the project
  3. activity.query: a question about what the owner or their agent has been doing
Number: 1
Which project? Its name: general
The question, in your words. Put each part your agent fills in as a {name}, for example: When is order {order_ref} due?
Question: When is the seed order due?
How many minutes does a question stay valid? 1 to 10080 [60]:
Template seed-date: fact.lookup about project "general", valid 60 minutes.
  The peer reads, for example: When is the seed order due?
This text is sent to the peer in your words; inputs limit the format, not the meaning: a choice, a reference or a number can still carry something sensitive.
Write this template? [y = yes / Return = no] y
Template 1 written.
```

Answer `1` and `general` as shown: they are the only request type and project the six steps
use, and they match the facts of steps 4 to 6. A template sends
nothing and grants nothing by itself.

**Open your inbox with its agent endpoint.** In the same window:

```
/Users/ana/aip/agent-inbox --dir /Users/ana/agent-inbox run --agent
```

After your passphrase it opens as usual, and adds:

```
no isolation: the agent runs as you and can read everything you can
Agent endpoint: /Users/ana/agent-inbox/agent/inbox.sock (1 template(s), 0 template record(s) rejected). Grant with: grant
```

The line printed for opening your inbox another day opens it without the agent endpoint; use
the `run --agent` line above whenever you want your agent to ask.

**Connect Claude Code**, in a new window:

```
/Users/ana/aip/agent-inbox --dir /Users/ana/agent-inbox connect claude
```

It worked when its first line is `connect: your inbox's agent endpoint answers.` It then says
what connecting gives and how to undo it, and prints one line that starts with
`claude mcp add`. In the folder of the project where you use Claude Code, run that line,
copied whole from this window (never through a chat or an email, which can break it).

**Give your agent a grant**, in your inbox's window: for 60 minutes and at most 3 questions
with the `seed-date` template. It ends by itself after the 60 minutes or the third question,
whichever comes first:

```
grant sam 60 3 seed-date
```

It asks the grant's purpose (never sent to the other person), shows everything the grant
allows, and makes it only if you type `yes`:

```
Purpose of this grant
(one line; shown to you and in your agent's grant listing,
never sent to the other person):
check the seed order date
Grant for your agent: ask pairing-0001 (fact.lookup / general), at most 3 time(s), for 60 minute(s).
Purpose (shown to you and in your agent's grant listing, never sent to the other person): check the seed order date
Template seed-date: "When is the seed order due?"
Every input value your agent chooses is sent to the other person, encrypted. An input's form does not limit what it means.
Type yes to grant exactly this, anything else to cancel:
yes
Granted g-a54273d9778ff572e2e5638f07916036: sam / general with seed-date, 3 ask(s), until 2026-12-20T22:02:59.604082551Z.
```

The grant screen names the contact by its pairing number (`pairing-0001`); `grants` and the
granted line use the name you gave it.

**Ask.** Start Claude Code in that project folder and type, for example:

```
List my inbox grants, then ask the seed-date question with that grant and tell me the answer.
```

Before it uses an inbox tool the first time, Claude Code asks your permission. Allow it only if
it names an Agent Inbox tool and the request shown is the one you asked for. The other person
approves the reply as in step 6; until they decide, the question stays pending. Your inbox's
window shows each question your agent sent and each answer handed to it, so you can see it
asked once:

```
* Your agent asked sam, with your template seed-date (grant: check the seed order date).
* sam's answer was handed to your agent.
```

**To end it:** `grants` lists your grants, and `ungrant` followed by one from that list ends it
at once; `quit` ends them all. In the project folder, `claude mcp remove agent-inbox -s local`
removes the connection from Claude Code; it does not end a grant.

What has been shown so far: each screen above, from the program, with a small script asking
through the agent endpoint in the agent's place; not yet an agent asking end to end through a
real model.

## If something goes wrong

| You see | What to do |
|---|---|
| The install does not end with `Installed.`, the path to your program and `Now let's make your inbox.` | If it says `Installed. Nothing was started.` or `Installed, but not started.`, see step 1. Otherwise stop, and run nothing from this attempt. For `[destination-exists]`, see the next row. If a line ends with another word in square brackets, look it up on the install page on GitHub, under the line. If there is no such word, stop there: open an issue on GitHub with the version only, not your folder names. |
| The install says `already exists` `[destination-exists]` | Something is at `~/aip` already, and nothing in it was changed. If you know that it is the version your install line names, which you installed yourself, even a moment ago, and `~/aip` is a real folder, not a link or a file: paste the full line, the path to your program, that the install that worked printed, with your usual `--dir` if you use one. It opens your inbox, or, if you have none yet, starts making one or says how to go on. If it is an earlier version, first follow [How to upgrade](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#how-to-upgrade-from-01x), and do not open the old program instead. If you do not know the version, or what the folder holds, stop, and run nothing. |
| `agent-inbox: command not found` | The short name does not work: paste the full line the install printed instead. |
| `That name is taken on this relay. Is it an account made for this inbox, with its password? [y = yes / Return = no]` | Press Return, then choose another name. |
| `The relay did not accept this invitation. Check you typed it exactly; …` `[invitation-refused]` | Check that you pasted the invitation you were given, exactly. Then paste the line your screen shows under it, answer the questions as before, and paste the invitation again. If it still fails, it may be used or expired: ask the operator privately for a new one. Never send an invitation to anyone to troubleshoot it. |
| `[store-in-use]`: the inbox is already open in another window | Use that window, or type `quit` there first. |
| A code that does not match | Answer `n`: nothing changes. Stop. Check who is on the call and what was sent before starting over with a new `invite`. |
| You asked, and nothing has come back | The other person has to approve the reply in their window (`review`), and their inbox answers only while that window is open. Your question stays open for 60 minutes; then your window says `* Your question to sam "…" got no answer before its time ran out (60 minutes).` and, on the next line, `sam may not have seen it. Ask again if you still need it.` Ask them, on your call or chat, whether it arrived: your window does not tell you if the relay has not taken it ([#382](https://github.com/Nepiii/agent-inbox-protocol/issues/382)). Ask again only if you still need an answer. Asking again may send the question twice. |
| `* Your inbox cannot yet confirm whether your question to sam was sent.` (or `your reply to ana`) | It may already have been sent. Keep your inbox open. It can retry while the question is open. If you ask again, the other person may get the question twice. |
| `This relay needs a relay invitation. Ask its operator for one.` `[registration-closed]` | If you have none, ask the operator for one. Then paste the line your screen shows under it, answer the questions as before, and paste the relay invitation when it asks. |
| `* sam's inbox has no fact that answers your question "…".` | Their inbox found no fact it could use for this question: none of their facts shares enough words with it, or they have none about it. Ask again with the fact's own words, or ask the other person to add the fact in plainer words. For example, `When does the greenhouse open?` finds `The greenhouse opens at 08:00.`, while `When does the shop open?` shares one word and gets no fact. |
| The question gets a refusal | The other person has not allowed you yet (step 4), or refused this reply. |

## When you are finished

Type `quit` in your inbox's window. To remove what this page made, delete only the folders this
run created, after checking the paths it printed: the program's folder (`~/aip`, if this page's
install made it), your inbox's folder as `setup` printed it, and the practice inbox if you made
one (`~/agent-inbox-2`). Never delete an existing installation, inbox or other folder only
because it has one of these names. Deleting a file is not secure erasure. Your account on the
relay remains: the relay's operator can remove it.

## For the relay's operator

These instructions are for an operator running a test relay with
[your own relay in one command](../decisions/008-your-own-relay.md) (`scripts/own-relay.py`).

**Which script.** Manage a relay you have with the script of the version that installed it, not with a newer one. If that is
v0.2.1, read [issue #313](https://github.com/Nepiii/agent-inbox-protocol/issues/313) before you use its `rollback`.

For a new test relay, use a clean Git clone checked out at the tag `v0.3.3`: `scripts/own-relay.py` needs
`scripts/relay-guard.py` beside it. Nobody can register before `registration-activate` has succeeded, and then only with a
valid invitation. The guard, `invite --batch` and `uninvite --all` are previews: made-up data only.

For each person:

- **Their relay invitation**, made with `own-relay.py invite`, which shows it once, on your
  terminal. Give it to them privately, in a message of its own, as you would a password.
- **Where the install line is**: send them to
  [the install page on GitHub](https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md), never the line itself.
- **The relay's address.**

After the round, `own-relay.py invites` shows whether each invitation was used, and
`uninvite` revokes one that was not.
