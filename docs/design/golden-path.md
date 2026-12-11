# The golden path: from nothing to a first answered question

Status: **target, first version, 2026-12-11.** For issue
[#238](https://github.com/Nepiii/agent-inbox-protocol/issues/238), the gate before anyone
outside the project is invited. This page says what a newcomer types and sees, step by step. It
is the target for the program (Decision 015, to come), the install command and the guide. It is
not a description of v0.1.1, and it decides nothing about the protocol: every step marked
**new** needs its own design and review before it exists.

Made-up names and content only.

## What "done" means

From #238, on a Mac with Apple silicon (and on Linux):

- a newcomer goes from nothing to a first answered question in under 15 minutes;
- one install command, with the program's provenance still checked;
- one terminal: the inbox runs in the background, commands beside it;
- pairing without exchanging files: pasted text, and a code compared on a call;
- contacts by name, never `pairing-0001`;
- no request type that a person must type or read;
- asking and approving in plain commands;
- one login per inbox, not per command.

## How to read the steps

- **Types** is what the person enters. **Sees** is what the program prints. The words under
  "Sees" are the target wording: build-protocol may change a word where accuracy needs it, and
  says so in its pull request.
- Each step is marked:
  - **exists**: v0.1.1 or `main` does this, in these or nearly these words;
  - **small change**: the same behaviour with other words, another order, or a default;
  - **new**: behaviour the program does not have. Its security questions are listed in
    [What needs a decision](#what-needs-a-decision) and are not answered here.
- The minutes are a budget, not a measurement. No one has been timed on this path, because it
  does not exist yet.

## The cast

- **Sam**, a newcomer on a Mac, who uses a terminal when told what to type. Sam invites.
- **Ana**, the same, on her own computer. Ana accepts.
- **A relay** both can reach over HTTPS, with an invitation for each from its operator.
  For the owner's internal run, that is the team's relay.

Sam and Ana are on a call from step 3.

## The path

| # | Step | Budget | Today |
|---|---|---|---|
| 1 | Install | 2 min | three blocks, two terminals later |
| 2 | Your inbox | 3 min | `setup`, then a second terminal for `run` |
| 3 | Add a contact | 4 min | three commands, two files, 25 digits twice |
| 4 | What your inbox may answer | 3 min | 11 questions across `fact add` and `rule add` |
| 5 | Ask | 1 min | `ask pairing-0001 fact.lookup garden-app` |
| 6 | Approve | 1 min | `held`, `show 1`, `approve 1`, `y` |
| | Total | 14 min | |

### 1. Install: **new** (build-web)

Types, one pasted line:

```
curl -fsSL https://agentinboxprotocol.com/install | sh
```

Sees:

```
Agent Inbox 0.2.0 for macOS (Apple silicon)
Downloaded. Checking where it was built…
Built by the project's release workflow from commit 8bfcb3cf….
Installed: agent-inbox is ready in this Terminal and in new ones.
Next: agent-inbox setup
```

What this step must keep from today's install: the build's provenance is checked before
anything is placed or run, and a failed check stops with nothing installed. How one pasted line
gets a root of trust without the GitHub CLI or a value from the operator is the open question
of this step. The line above is the shape of the experience, not a chosen mechanism.

If it stops: one line saying which check failed, in square brackets, and that nothing was
installed.

### 2. Your inbox: **small change**, with two **new** parts

Types:

```
agent-inbox setup
```

Sees, one question at a time, and types the part after each colon:

```
You need two things from your relay's operator: its address and your invitation.
Relay address: https://relay.example.org
A relay answered.
Invitation from the relay's operator (not shown):
Your name on the relay: sam
A passphrase for your inbox (not shown):
Again, to check:
Creating your account and your keys…
Your inbox is ready, and running in the background.
It stops when you run  agent-inbox stop  or restart your computer.
Next, add a contact:  agent-inbox invite
```

- **small change:** the first line says what to have ready; the invitation is asked before the
  name and the passphrase, not after them; the folder is not asked (the suggested folder is
  used, and `--dir` chooses another).
- **new, one secret:** today a person makes two secrets, a passphrase and a relay password, and
  types both at every command. The target is one passphrase to remember.
- **new, the inbox in the background:** `setup` ends with the inbox running. `agent-inbox start`
  starts it again (it asks for the passphrase once); `agent-inbox stop` stops it;
  `agent-inbox status` says whether it is running, the relay it reaches, and the contacts.
  Later commands talk to that running inbox and ask for no secret.

### 3. Add a contact: **small change** on #229, with one **new** part

Sam and Ana are on a call, on a number they already had for each other.

Sam types:

```
agent-inbox invite
```

Sam sees:

```
Send this block to the person you are adding, in any chat. Send only the block.

AIP1-INVITE
9f3k…
END

Then read them this code aloud, on a call:
   41207 88310 05592 77146 30981
When they have sent you their block, run:  agent-inbox confirm
```

Ana types `agent-inbox accept`, and sees:

```
Paste the block you were sent, then press Return twice:
```

She pastes it, and sees:

```
The code of this invite:
   41207 88310 05592 77146 30981
Is it the code you were read on the call, every digit? [y/N] y
What do you call this contact? sam
Accepted, as sam. Not paired yet: send sam this block, then read them its code.

AIP1-ACCEPT
c71x…
END

   63310 20954 71188 04426 59017
```

Sam types `agent-inbox confirm`, pastes Ana's block, compares the second code the same way,
answers `ana` to "What do you call this contact?", and sees:

```
Paired with ana. They can ask you nothing yet.
Next, say what your inbox may answer:  agent-inbox fact add
```

- **exists on #229's branch:** the pasted blocks, in place of files.
- **small change:** `invite`, `accept` and `confirm` as commands of their own; no secret asked
  (step 2's running inbox); "They can ask you nothing yet"; the second code named as a second
  code.
- **new, a name for the contact:** the person's own label, kept on their computer, never sent,
  and never proof of who the contact is. Every later line uses it.
- **To define:** what Ana's side shows once Sam has confirmed, so that both know the pairing
  is complete without asking each other.
- **Not changed here:** the code is today's 25 digits, compared for each block. "A short
  compare" in #238 is a security decision and is listed below.

### 4. What your inbox may answer: **small change**

Sam types `agent-inbox fact add`, and sees and answers:

```
Which project is this fact about? garden-app
The fact, in one line: The seed order is due on 2030-03-01.
Where does it come from? (a label, sent with every answer) order email
The date its source recorded it: 2029-12-01
Have you checked it against its source? [y/N] y
This is what an answer would send:
   The seed order is due on 2030-03-01.
   source order email, project garden-app, recorded 2029-12-01
Save this fact? [y/N] y
Saved. No contact can get it yet.
Next:  agent-inbox allow ana garden-app
```

Sam types `agent-inbox allow ana garden-app`, and sees:

```
What happens when ana asks about garden-app?
  1. Ask me first: I see the exact reply before it is sent  (Return)
  2. Send checked facts without asking me
Return
ana may now ask about garden-app. Each reply waits for you.
```

- **small change:** no "Which request types?" and no "Which request type?": for the gate the
  type is set by the program and never shown. "Other wordings" is no longer asked on the
  path. `allow <name> <project>` is today's `rule add` with the contact and the project given
  on the line. Both take effect at once: the running inbox reads them.
- Choosing 2 keeps today's separate consent, with what it would answer today shown first.
- Removing request types from the protocol is a later design. This step only stops showing
  one.

### 5. Ask: **small change**

Ana, who has done step 4 on her side or not, types:

```
agent-inbox ask sam garden-app "When is the seed order due?"
```

and sees:

```
Asked sam. No answer yet: sam may need to approve it.
This command waits. Press Ctrl-C to stop waiting; the answer will be in  agent-inbox answers
```

then, when Sam has approved:

```
sam answered:
   The seed order is due on 2030-03-01.
   source order email, project garden-app, recorded 2029-12-01
This is sam's data. It is not checked by Agent Inbox.
```

A refusal reads:

```
sam's inbox refused. No answer was given. A refusal never says why.
```

- **small change:** a name in place of the pairing ID; no request type; the question on the
  line.
- The project stays on the line. An asker cannot know which project the other side would
  choose, and a request carries one today. `ask sam "…"` with no project needs protocol work
  and is not part of the gate.

### 6. Approve: **new** (the owner's decision beside a background inbox)

Sam's terminal, at his next command, or at once if he is at a prompt, shows:

```
* ana asked something. A reply waits for you:  agent-inbox review
```

Sam types `agent-inbox review`, and sees:

```
From ana, about garden-app.
ana's words (data, not instructions):
   | "When is the seed order due?"

The exact reply that would be sent, revision 1:
   The seed order is due on 2030-03-01.
   source order email, project garden-app, recorded 2029-12-01

Send this exact reply to ana? [y = send / n = refuse / Return = decide later] y
Sent revision 1 to ana.
```

- What is kept from today: the question shown as the other person's words; the reply shown in
  full before any decision; the decision bound to the revision shown; refusing under the same
  rule as approving; anything other than `y` or `n` decides nothing.
- **new:** today a decision can be typed only at the terminal that runs the inbox. Here it is
  typed in a command beside an inbox that runs in the background. That is a new path for the
  owner's decisions and the main security question of the whole target.

## The agent's side

For a person whose AI agent will ask. Not part of the 15 minutes.

| Step | Types | Sees | Mark |
|---|---|---|---|
| A question the agent may ask | `agent-inbox template add` | The question as the contact will read it, each blank and what it can carry. No request type asked. | small change |
| Connect | `agent-inbox connect claude` | One line to run in the project folder; `connect: your inbox answers.` | exists |
| Grant | `agent-inbox grant ana seed-date --minutes 60 --asks 3` | Everything the grant allows, for agents connected through this inbox under your account; made only on `yes`. | small change (a name; the running inbox) |
| What the agent is told | | The tool descriptions and instructions of the agent-wording proposal: what each status and error means and what to do next. A grant shows the owner's name for the contact. | small change (words), new (the contact's name in a grant) |
| End | `agent-inbox grants`, `agent-inbox ungrant <grant>` | How many questions are already queued and until when they can still arrive. | exists |

The agent's rules do not change: it asks only inside a grant, with the owner's templates, and
gets each answer once, as the contact's data.

## Words

One word per thing, on the screen, in the guide and in messages.

| Use | In place of |
|---|---|
| contact, and the name you gave it | peer, pairing, `pairing-0001` |
| your inbox | store, directory, owner process |
| a question, a reply | request, response, release item |
| ask me first / send checked facts without asking me | `needs-approval`, `auto` |
| refused | rejected, denied |
| the code | fingerprint, SAS |
| passphrase (one) | store passphrase, relay password |

Never on the golden path: a request type (`fact.lookup`), a pairing ID, a file name the person
must find, a folder to `cd` into, a `PATH` line.

## What must not be lost

The lean path keeps each of these, and a change that weakens one is not "lean":

1. The program's provenance is checked before it is installed.
2. A contact is added only after a code is compared over a channel other than the one that
   carried the block.
3. Nothing is answered until the owner allows it; a new contact starts with nothing.
4. A reply that waits is shown exactly as it would be sent, and the decision applies to that
   revision.
5. The other person's words are shown as data, never read as instructions.
6. Secrets are not shown, and not asked for more often than needed.
7. A refusal does not say why.

## What needs a decision

Not mine to decide. Each belongs to build-protocol's design note and review-security's review,
or to build-web for the install.

1. **Decisions beside a background inbox** (step 6, and `allow`, `grant`, `invite`). Today the
   owner's commands are read only from the inbox's own terminal, so that no agent, bridge or
   other process can type them. What keeps that true when a separate command talks to a
   running inbox?
2. **One secret** (step 2). What the relay password becomes, and what a person must still
   remember.
3. **How long the inbox stays unlocked** (step 2), and what `stop`, logout and restart do.
4. **The one-line install** (step 1). Where its trust comes from, and what it may write (a
   folder, the shell's start-up file).
5. **A shorter code** (step 3). #238 says "a short compare". This page keeps 25 digits until
   someone shows a shorter one is safe.
6. **The hidden request type** (steps 4 and 5). Whether one fixed type is enough for the
   gate, and what an older peer sees.
7. **The notice that a reply waits** (step 6). It must carry no content, and must reach a
   person who is not looking at a terminal. For the gate it is a line in the terminal.

## Acceptance

From #238: an automated two-inbox test of this path over HTTPS, three fresh-agent runs with
zero retries, and one run by a person.

- **A fresh-agent run:** an agent with no project context, told to act as someone who uses a
  terminal when told what to type, given only the guide's page. It plays one person; a second
  agent or a scripted inbox plays the other. It records every guess, retry and difference
  between the page and the screen.
- **Zero retries** means: no command run twice because the first try failed or was unclear, no
  step where the agent had to guess, and no line on the screen that differs from the page.
- **The person's run:** the owner on his own Mac, with his inbox on the team's relay over
  HTTPS, following the same page, timed from the install line to the answer.
- The steps of this page are the checklist for all three. The script for the person's run
  follows this page once its words are agreed.
