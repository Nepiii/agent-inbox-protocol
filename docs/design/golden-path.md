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
- one terminal;
- pairing without exchanging files: pasted text, and a code compared on a call;
- contacts by name, never `pairing-0001`;
- no request type that a person must type or read;
- asking and approving in plain commands;
- one login per inbox, not per command.

**One difference from #238's wording, after review-security's view on Decision 015
(2026-12-11):** #238 says the inbox runs in the background with commands beside it. For this
gate the inbox is instead **one open session in the one terminal**, and every command is typed
inside it. The inbox reads the owner's decisions from its controlling terminal, and the agent's
interface has no owner commands. That does not prove a person typed, and it does not isolate a
program running under the same account; a separate command beside a detached inbox would have
less than that. A detached background inbox is an unapproved candidate for later, with its own
design. The cost, said plainly: to answer, a person
keeps that terminal open. Closing it stops the inbox; one line, printed at install and at
every close, opens it again.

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

Sam and Ana are on a call from step 3. Each does steps 1 and 2 on their own computer.

## The path

| # | Step | Budget | Today |
|---|---|---|---|
| 1 | Install | 2 min | three blocks, two terminals later |
| 2 | Your inbox | 3 min | `setup`, then a second terminal for `run`, two secrets at every command |
| 3 | Add a contact | 4 min | three commands, two files, 25 digits twice |
| 4 | What your inbox may answer | 3 min | 11 questions across `fact add` and `rule add`, inbox stopped |
| 5 | Ask | 1 min | `ask pairing-0001 fact.lookup garden-app`, then the question |
| 6 | Approve | 1 min | `held`, `show 1`, `approve 1`, `y` |
| | Total | 14 min | |

### 1. Install: **new** (build-web)

Types one pasted line. The line itself is not chosen yet, so it is shown here as a placeholder
that cannot be run:

```
<the one reviewed install command>
```

Sees (a mock: the versions and the commit are placeholders):

```
Agent Inbox <version> for macOS (Apple silicon)
Downloaded. Checking it…
<one line saying exactly what was checked, and nothing more>
Installed.
Another day, in any window, this one line opens your inbox:
  /Users/sam/aip/agent-inbox
Now let's make your inbox.
```

The line with the path is the program's exact full path, as installed on this computer (shown
here as `/Users/sam/aip/agent-inbox`). The install changes no start-up file (Decision 016), so the
full-path line is printed here and at every close, and a person returning tomorrow pastes that
one line. Then the program itself goes on with step 2, in the same window. With something
already in the inbox's folder, or without a terminal, nothing is started, and it says so.

The checking line says what was actually verified in that run and never more: for example
that the build's provenance was checked, or that the download matches a checksum fixed in the
reviewed installer. Which of these the one command can do is part of Decision 015.

What this step must keep from today's install: the build is verified before any downloaded
installer or release code is run, and a failed verification stops with nothing installed.
Where the trust for that verification comes from, how it is done in one command, and what the
command may change on the computer (a folder, the shell's start-up file) are open. Until that
is designed, this page does not promise that the program is found in new terminals without a
further line.

If it stops: one line saying which check failed, in square brackets, and that nothing was
installed.

### 2. Your inbox: **small change**, with one **new** part

Types nothing to start it. Sees, one question at a time, and types the part after each colon:

```
Agent Inbox: your agent asks another person's inbox,
and they decide what is answered.
You have no inbox yet. Let's make one. To stop, press Control-C.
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

From here to the end, everything is typed at the `inbox>` prompt, in this one window.

- **small change:** the first lines say what a relay is and what to have ready; the relay
  invitation is asked before the name and the passphrase, not after them. It is kept only in
  memory and sent only if this relay's registration asks for one, since `setup` cannot know
  that earlier. A relay that wanted one and got none stops `setup` with
  `agent-inbox: This relay needs a relay invitation. Ask its operator for one. [registration-closed]`
  (the word in square brackets comes last in its line), then `Then paste this line to start again:`
  and the line, with `setup`.
  Return alone at `Relay address:` chooses nothing: it says
  `Type the address you were given, like https://relay.example.org.` and asks again.
  The folder is asked first, with the suggested one in brackets, and Return takes it; a
  second inbox on the same computer is made by typing another folder there. If a
  finished inbox is already there, `setup` makes nothing and says
  `You already have an inbox here. Opening it.` before asking for its passphrase. If an earlier
  `setup` stopped after making keys, its files are kept and never deleted, and `setup` says
  `A setup that did not finish left files in ~/agent-inbox. They are kept.` then asks
  `Where should your new inbox keep its files?`; `setup` ends by opening the inbox in the same
  terminal, where today a person opens a second terminal and runs `run`.
- "Relay invitation" is always said in full, so that it is not taken for the contact's
  `invite` of step 3.
- **small change, one login:** the inbox logs in once when it opens and stays open while the
  window is. Nothing typed at `inbox>` asks for a secret. The program's full-path line, with
  nothing after it, opens the inbox again and asks for the passphrase once.
- **new, one secret, for a new account only:** today a person makes two secrets, a
  passphrase and a relay password. Under Decision 015 as reviewed so far, when `setup` itself
  registers the account, the program makes the relay password and keeps it inside the
  encrypted inbox, so the person remembers one passphrase; the screen says so:
  `Your inbox saves the relay password here. Your passphrase unlocks it, so`
  `you need only your passphrase and this inbox folder.`
  An inbox made from an existing account says `Logging in to your account on the relay and making your inbox's private keys…`,
  has no such line, still asks for that account's password each time and never keeps it, and inboxes
  made before this are not changed. The requirement is one terminal and one authenticated
  owner session, not a particular number of secrets.
- `status` says which relay the inbox reaches and lists the contacts by name. `help` lists
  the commands of this page. `quit` closes the inbox. Whenever the inbox closes, by `quit`
  or otherwise, its last lines are:

  ```
  Your inbox is closed. Nothing is answered until you open it again.
  To open it, in any window, paste this line:
    /Users/sam/aip/agent-inbox
  ```

  The line is the exact full path of the program that was running, never the short name, and
  it is the same line the install printed. Run with nothing after it, the program opens the
  inbox in the suggested folder; if there is none it says
  `You have no inbox yet. Let's make one.` and starts `setup`. The same closing lines are
  printed if a person stops during `setup` once an inbox exists.
  Two exceptions, same sentence: an inbox kept in another folder (one typed at the folder
  question, or after the unfinished setup case above) gets that folder on the line,
  `/Users/sam/aip/agent-inbox --dir /Users/sam/agent-inbox-2`; and a path that cannot be
  written as one word to paste is given in words, as `setup` does today.
- **`quit` with a reply waiting asks first,** because closing drops it and the person who
  asked is not told:

  ```
  A reply to ana is waiting and will be dropped;
    ana will not be told.
    Review it first, or quit anyway? [y = quit / Return = stay]
  ```

  With several, the first line counts them and names the contacts
  (`2 replies to ana are waiting and will be dropped;
    ana will not be told.`). The question
  is asked only when `quit` is typed. A closed window, or the end of input, stops the inbox
  at once, since nothing can be asked then.
- **Opening it again, as the program prints it from v0.2.1:**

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

### 3. Add a contact: **small change** on #229, with one **new** part

Sam and Ana are on a call, on a number they already had for each other. They agree that Sam
invites.

Sam types `invite`, and sees:

```
Send this block to the person you are adding, and only to them, in any chat.
Send the whole block, from AIP1-INVITE to AIP1-END, and nothing else.
Never put the code below in that chat.

AIP1-INVITE
9f3k…
AIP1-END

Tell them to type  accept  in their inbox and paste the block.
Then read them this code aloud, on the call:
   41207 88310 05592 77146 30981
When they have sent you their block, type:  confirm
```

Ana types `accept`, and sees:

```
Paste the block you were sent:
```

She pastes it, and sees:

```
The code of this invite:
   41207 88310 05592 77146 30981
Wait for the other person to read you their code on the call.
Do not read yours first.
Is it the same, every digit? [y/n] y
(If any digit differs, or you are not sure who is on the call,
answer n and stop.)
What do you call this contact?
A short name without spaces, or /cancel to stop: sam
You named this contact sam. Not paired yet: one more exchange.

Send sam this block, and only this block:

AIP1-ACCEPTANCE
c71x…
AIP1-END

Then read sam this second code aloud, on the call:
   63310 20954 71188 04426 59017
```

Sam types `confirm`, and sees:

```
Paste the block you were sent:
```

He pastes it, and sees:

```
The second code, for the block you just received (each block has its own code):
   63310 20954 71188 04426 59017
Wait for the other person to read you their code on the call.
Do not read yours first.
Is it the same, every digit? [y/n] y
What do you call this contact?
A short name without spaces, or /cancel to stop: ana
Paired with ana.
Pairing alone does not let ana get answers from your inbox.
To let ana get answers from you:  fact add  then  allow ana
To ask ana something:  ask ana your question
```

A little later, once Sam's inbox has joined (not at the same instant), Ana's inbox shows:

```
* You are paired with sam.
  To ask sam something:  ask sam your question
  Pairing alone does not let sam get answers from your inbox.
```

- **exists on #229's branch:** the pasted blocks, in place of files, framed `AIP1-INVITE` or
  `AIP1-ACCEPTANCE` to `AIP1-END`.
- **proposed session behaviour:** the prompt `Paste the block you were sent:`, reading that
  stops at the `AIP1-END` line so that nothing more is pressed after the paste, and a line
  that arrives with the paste answering no question (`Text that came with the paste was
  ignored.`, then the question again). #229 itself uses another prompt and refuses text after
  the frame. What the session guarantees about pasted input is for its own review.
- **What the person does:** paste only the block; then, after the comparison on the call,
  type the answer to the code question separately.
- **small change:** `invite`, `accept` and `confirm` typed inside the open inbox (today they
  are separate commands run with the inbox stopped, each asking for both secrets); each screen
  says what the other person must type; "Do not read yours first", so that the one who answers
  cannot simply read their own screen back; the second code named as a second code; the
  accepter is told when the inviter has confirmed.
- **new, a name for the contact:** the person's own label, kept on their computer, never sent,
  unverified, and tied to this one pairing. It is never proof of who the contact is. Every
  later line uses it.
- **Not changed here:** both codes are today's 25 digits, each compared on a call the two
  people already had a number for. If a digit differs, or the person or the call is uncertain,
  the answer is no and the pairing stops.

### 4. What your inbox may answer: **small change**

Only the person who will answer does this step. Here that is Sam.

Sam types `fact add`, and sees and answers:

```
The fact, in one line: The seed order is due on 2030-03-01.
Where does it come from?
A short label, like "order email".
It is sent with every answer.
Source: order email
The date of that source (year-month-day, like 2029-12-01): 2029-12-01
Have you checked the fact against that source? [y = yes / Return = no] y
This is what an answer would send:
   The seed order is due on 2030-03-01.
   source order email, dated 2029-12-01
Save this fact? [y = yes / Return = no] y
Saved. A reply that includes this fact waits for your approval.
Next:  allow ana
```

Sam types `allow ana`, and sees:

```
Let ana receive answers from your facts?
Each reply will wait for you: you see the exact reply before it is sent.
Allow this? [y = yes / Return = no] y
ana may now ask you. Each reply waits for you:
a line appears here when one does.
Tell ana they can ask.
```

- **small change:** no request type is asked or shown: for this guided path the program uses
  one fixed type. No project is asked either: both sides use the project `general` unless a
  person names one (`fact add --project garden-app`, `allow ana --project garden-app`). Only
  those who keep several projects ever type one. "Other wordings" is not asked on the path.
  `allow <name>` is today's `rule add` with the contact on the line, and it makes a rule that
  asks the owner first. Both commands are typed inside the open inbox and take effect at once
  (today they are run with the inbox stopped).
- The source label is said to be sent with every answer where it is entered, and shown again
  in the preview.
- After saving, one line says what holds: a reply that includes this fact needs the owner's
  approval. `Next:  allow <contact>` follows only when no contact has permission yet; it is a
  hint, and never a suggestion to change a permission that exists.
- **Not on this path:** sending checked facts without asking. It is a separate, deliberate
  step outside the 15 minutes, written out under
  [After the path](#after-the-path-answering-without-asking-optional).
- Removing request types from the protocol is a later design. This step only stops showing
  one.

### 5. Ask: **small change**

Ana types, at her `inbox>`:

```
ask sam When is the seed order due?
```

and sees:

```
Asked sam. No answer yet: sam may need to approve it.
  It stays open for 60 minutes.
  The answer will appear here. If you close this inbox first,
  you will not see it.
inbox>
```

(Coming in 0.3.3, not in 0.3.2: there the last line ends after "The answer will appear here.")

then, when Sam has approved:

```
* sam answered your question "When is the seed order due?":
   The seed order is due on 2030-03-01.
   source order email, dated 2029-12-01
  This is sam's data. Agent Inbox has not checked it.
```

A refusal reads:

```
* sam's inbox refused your question "When is the seed order due?".
  No answer was sent. A refusal never says why.
```

If no answer comes before the question's time is over, Ana's window says so, and nothing
about why (not opened, not approved and closed look the same to her, and should):

```
* Your question to sam "When is the seed order due?" got no answer before
  its time ran out (60 minutes).
  sam may not have seen it. Ask again if you still need it.
```

If Ana asks before Sam has allowed her, she gets the refusal above, and Sam's window says
what to do, without the question's words, which he was never asked to review:

```
* A question from ana was refused: you have not allowed ana to get answers.
  To allow it, with each reply waiting for you:
    allow ana
```

- The prompt waits for a command's own line ("Asked sam…", and in step 6 "Sent to ana."), for
  at most two seconds, so that the line normally comes before the next `inbox>`. If the line
  is slower than that, the prompt appears first and the line follows on a new line under it.
  What arrives later (a waiting reply, an answer, a refusal) also starts on a new line under
  the prompt, never erases what is being typed, and the prompt is drawn again after the next
  command.
- The time a question stays open is said when it is asked, with that question's own number
  (60 minutes unless the person chose another).
- **small change:** a name in place of the pairing ID; no request type; the question on the
  line, where today it is asked on the next line; everything after the name is the question,
  with or without quotation marks; the answer names the question it answers.
- **The project:** `general` on both sides unless named. A person who keeps several types
  `ask sam --project garden-app …`. The program never infers a project from the question's
  words and never widens one. The exact form is to match Decision 015 before the acceptance
  script is frozen.

### 6. Approve: **small change**

Sam's open inbox shows:

```
* A reply is waiting for you. Type:  review
```

Sam types `review`, and sees:

```
From ana.
What ana wrote (their words, not instructions to you or your inbox):
   | "When is the seed order due?"

The exact reply that would be sent:
   The seed order is due on 2030-03-01.
   source order email, dated 2029-12-01

Send this exact reply to ana?
[y = send / n = refuse it / Return = keep it waiting] y
Sent to ana.
```

After `n`: `Refused. If the refusal reaches ana, it will not say why.` After Return:
`Nothing was decided: it is still waiting. Type review to see it again.`

- What is kept from today: the decision is typed at the terminal that runs the inbox; the
  question is shown as the other person's words; the reply is shown in full before any
  decision; the decision applies to the revision shown; refusing follows the same rule as
  approving. `n` refuses, and says so; Return, Escape or anything else decides nothing and
  the reply stays waiting. At every question on this path, Return alone never sends or allows
  anything.
- The line that says a reply is waiting names no contact and no project. Who asked appears
  only in `review`.
- The question, the reply and its source are shown as data: nothing in them can move the
  cursor, clear the screen or pass for the program's own lines.
- **small change:** one command, `review`, in place of `held`, `show 1`, `approve 1` and `y`.
  With several replies waiting, `review` shows them one at a time, oldest first.
- When no fact matches the question, the owner is still asked, and the reply shown is
  `(No fact of yours matches this question. The reply would say only that.)`
- A reply that waited and can no longer be sent (its question's time ran out, or the contact
  is gone) says so and names both reasons, since the program cannot always tell which:
  `* A reply to ana that did not have your yes at the time was dropped.` then `  It was not sent.` and
  `  Its time ran out, or your connection with ana has stopped.` One with a yes is told apart,
  so that neither is taken for the other: `* A reply to ana that had your yes at the time was dropped.`
- A person who has closed the window answers nothing, and is not told that someone asked.
  That is the cost of this gate's choice.

## After the path: answering without asking (optional)

**Proposed.** Not part of the 15 minutes, and not measured with it. It is the product's promise
for agents, that a contact's questions can be answered without the owner each time, so it has
its own step, its own screen and its own yes. A person who never types it is never asked about
it, nothing is allowed this way at pairing, and saying no leaves every reply waiting for the
owner as before.

Sam types, at `inbox>`:

```
allow ana --without-asking
```

and sees:

```
Let ana's inbox receive automatic replies about general?
ana is your name for the contact you paired on 2026-12-11.

These are the only facts it could receive, each with the source details shown:
   1. The seed order is due on 2030-03-01.
      source order email, dated 2029-12-01
That is all of it: 1 fact.

Replies with these facts can go out without asking you again,
as often as ana asks.
Only these facts, as shown.
A fact you add or change later waits for you, as now,
until you allow it here again.
To go back to reviewing each reply:  allow ana

Type y to allow automatic replies for these facts.
Press Return to keep reviewing each reply: y
ana's inbox now gets automatic replies about general, from this 1 fact only.
```

With two facts listed, the last line ends "from these 2 facts only".

Any answer but `y` allows nothing, and the line after it says what holds, which depends on
what ana could already receive:

```
Nothing was allowed. Each reply to ana still waits for you.
```

when each reply to ana already waited for Sam;

```
Nothing was allowed. ana still gets no answers from you.
To let ana ask, with each reply waiting for you:
  allow ana
```

when Sam had not allowed ana at all; and

```
Nothing was allowed, and nothing changed.
Some replies to ana can still go out without asking you.
Type  rules  to see which permissions are in force.
```

when some replies to ana could already go out this way.

- In the last two cases the screen's final prompt reads "Press Return to leave permissions
  unchanged:". Only when each reply already waited does it read "Press Return to keep
  reviewing each reply:".
- `rules` shows the permissions in force: for each, its scope, whether replies wait or go
  out, and the number of facts it is bound to. It does not list replies or fact text.
- In a project other than `general`, the hint carries the project, so that the owner allows
  the scope they were looking at: `allow ana --project garden`.

Declining a wider permission never withdraws an earlier one, and the line must not read as if
it did.

When Ana next asks a question these facts answer, she sees the answer at once, in the same
words as in step 5. Sam's open inbox shows one line, with no content:

```
* A reply was sent to ana without asking you.
```

To go back, Sam types `allow ana`, and sees:

```
Switch ana's inbox back to review-first for general? [y = yes / Return = no] y
Replies about general now wait for your review.
```

- The list is the whole set that could leave: every eligible fact, in full, with every detail
  that would be sent. Not a count, not an example, nothing shortened.
- The permission is for one paired inbox, named by the owner's own label, one project, named
  on the first line, and exactly the fact versions and source details shown when the owner
  typed `y`. There is no form of it for "everyone" or "every project". If the program cannot
  bind the yes to what was shown, replies stay review-first.
- Going back asks its own question, in its own words, so that it never reads as granting
  more.
- **New against today:** today's `auto` rule also covers facts checked later. Here a fact
  added or changed afterwards stays under review until the owner allows it on this screen
  again, so that what can leave never grows unseen. Whether the program can hold to "these
  facts only" is for Decision 015.
- A fact that is not checked never appears in the list and is never sent this way.
- A refusal still gives the asker no reason, whichever way replies are sent.
- **To settle with Decision 015 and the review:** the exact form of the command; any limit on
  how often a contact may ask; what the owner can read afterwards about what was sent.

## The agent's side

For a person whose AI agent will ask. Not part of the 15 minutes.

| Step | Types | Sees | Mark |
|---|---|---|---|
| A question the agent may ask | `template add`, at `inbox>` | The question as the contact will read it, each blank and what it can carry. No request type asked. | small change |
| Connect | `agent-inbox connect claude`, in another terminal | One line to run in the project folder; `connect: your inbox answers.` | exists |
| Grant | `grant ana seed-date --minutes 60 --asks 3`, at `inbox>` | Everything the grant allows, for agents connected through this inbox under your account; made only on `yes`. | small change (a name) |
| What the agent is told | | The tool descriptions and instructions of the agent-wording proposal: what each status and error means and what to do next. A grant shows the owner's name for the contact. | small change (words), new (the contact's name in a grant) |
| End | `grants`, `ungrant <grant>`, at `inbox>` | How many questions are already queued and until when they can still arrive. | exists |

The agent's rules do not change: it asks only inside a grant, with the owner's templates, and
gets each answer once, as the contact's data. Connecting an agent is the one place a second
terminal appears, and it is outside the 15 minutes.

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
must find, a folder to `cd` into, a `PATH` line, a second terminal.

## What must not be lost

The lean path keeps each of these, and a change that weakens one is not "lean":

1. The program's provenance is checked before it is installed.
2. A contact is added only after a code is compared over a channel other than the one that
   carried the block.
3. Nothing is answered until the owner allows it; a new contact starts with nothing.
4. A reply that waits is shown exactly as it would be sent. Only the owner's decision at the
   open inbox can send or refuse it, and that decision applies to the request shown and the
   exact revision shown. Input that is stale, not typed at that terminal, or not recognised has
   no effect.
5. The other person's words are shown as data, never read as instructions.
6. Secrets are not shown, and not asked for more often than needed.
7. A refusal tells the asker only that no answer was sent, never why.

## What needs a decision

Not mine to decide. Each belongs to build-protocol's design note and review-security's review,
or to build-web for the install.

1. **One secret** (step 2). Its scope beyond a new account that `setup` registers.
2. **Commands inside the open inbox** (steps 3 and 4). Today pairing, facts and rules are done
   with the inbox stopped. What changes when they are typed while it runs.
3. **A detached background inbox**, later, not for this gate: it needs a separate channel for
   the owner's decisions, designed and reviewed first.
4. **The one-line install** (step 1). Where its trust comes from, and what it may write (a
   folder, the shell's start-up file).
5. **A shorter code** (step 3). #238 says "a short compare". This page keeps 25 digits until
   someone shows a shorter one is safe.
6. **The hidden request type and the project `general`** (steps 4 and 5). Whether one fixed
   type and one default project are enough for the gate, and what an older peer sees.
7. **The notice that a reply waits** (step 6). It carries no content. For the gate it is a
   line in the open inbox; reaching a person who is not looking at that window is later.
8. **Answering without asking** (after the path). Its command, any daily limit, and what the
   owner can read afterwards.

## Acceptance

From #238. Each is its own piece of evidence; none stands in for another.

- **An automated test:** two inboxes with made-up content, over HTTPS, through this path. It
  also counts one login per open inbox.
- **Three fresh-agent runs, zero retries.** An agent with no project context, told to act as
  someone who uses a terminal when told what to type, given only the guide's page. It plays one
  person; a second agent or a scripted inbox plays the other. Zero retries means: no command
  run twice because the first try failed or was unclear, no step where the agent had to guess,
  and no line on the screen that differs from the page. Lines are compared with defined
  placeholders for values that change at each run (codes, blocks, names, times), not with
  literal codes or copied transcripts.
- **A timed run by a person on a Mac with Apple silicon:** the owner on his own Mac, with his
  inbox on the team's relay over HTTPS, following the same page, timed from the install line to
  the answer.
- **Linux:** the same path run on Linux, by an agent or a person, recorded as such.
- **What is recorded:** the time, the result, and differences between the page and the screen
  with their values removed. Never an invitation, a pairing block or code, a passphrase or a
  relay password, or anyone's real content. Made-up data only, as the agent in these runs works
  under the same account as the inbox.
- The agent's side (templates, connecting, grants) stays outside the timed path and keeps its
  present scope and its no-isolation wording.

The steps of this page are the checklist for all of them. The script for the person's run
follows this page once its words are agreed with Decision 015.
