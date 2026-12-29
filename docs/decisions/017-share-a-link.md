# Decision 017: share a link (0.3)

Status: **accepted** (2026-12-20): the Product Lead's decision, on the owner's vision for 0.3, after
review-security cleared the design in three review rounds
(layer 2, the closed box, first; then the protocol: the link and its connect, account creation,
the snapshot and consent, the automatic-send record, door 2's enrolment and OAuth, room setup
and the door 2 lease). Design only: no code is approved by it, and none of it merges before
v0.2.0 ships. Each flow has its states and the
failure tests that must pass before its code merges. The experience (the screens and their
words) is design-ux's; this note makes its needs true or refuses them. The isolation facts come
from primary sources (kernel documentation, man pages, Apple's documentation and developer
forums, the bubblewrap, Codex, Chromium and Bazel sources) with local probes, and the connector
facts from the vendors' own documentation, read 2026-12-20. Synthetic names only.

## Amendment 1 (2026-12-25): the first 0.3, "share a project"

Decided by the Product Lead on 2026-12-25. It says what the first 0.3 is. **Where it differs from the text below, it holds.**
What it defers stays below as the design for later, and no code of it is built or merged for the first 0.3.

### The outcome

Sam shares a project folder with Ana by one private message. Ana asks it questions in her inbox. Sam's inbox finds
passages by plain word search, Sam picks, sees exactly the text that leaves, and says yes. Ana gets the project's own words with
the file and the lines. No model chooses or writes a live answer. (Sam's own agent can have prepared a page beforehand: `ANSWERS.md`, below.)

**The promise** (the project's owner, 2026-12-25): "Your project answers, and you approve each reply. Your agent can help prepare the answers in
advance." An agent that answers by itself comes later.

**When it works:** "Once you have opened it and let it keep running, your inbox works while your computer is awake and online." After a restart it has to be opened again. A
question waits up to 7 days. Every answer needs Sam's yes in the inbox window.

**What may go through it.** This is a first trial of a draft protocol that nobody outside the project has reviewed. So:

- Sam's screen, when sharing: "Share only material you have permission to publish. Nothing confidential yet."
- Ana's screen, when connecting: "Ask only what you could publish. Put nothing confidential in your questions."
- It holds for names, paths, the example, a page an agent prepared, questions and Sam's own lines: no confidential, personal, credential or customer
  material. The link itself is a secret all the same.
- **The limits, in the docs in these terms:** the relay sees accounts, times and sizes; whoever receives text can keep it or pass it on; agents and the companies that
  run their models may see it; no filter and no prompt of ours enforces confidentiality, and no text of ours says so.

### What holds, what is replaced, what waits

| Part of this decision | In the first 0.3 |
|---|---|
| The snapshot, its staging, consent and removal (layer 1) | holds, with "Which files" and "How the copy is made" below |
| The link's text form, what is pinned, never echoed (layer 1) | holds, with two members added |
| Guest accounts and batches of guest invitations | holds |
| The connect envelope, authentication first, room setup (layer 1) | holds, with "Connecting" below |
| The guest's account creation ("The requester's side") | holds; no name and no daily number is asked |
| The closed box (layer 2) and the model (layer 3) | **wait** |
| The output check (layer 4) | replaced by "An answer is a quote" below; "Rechecked at release" holds |
| Sending without asking, and its rules | **wait**; every answer waits for Sam |
| The inbox with no window open | replaced by "With the window closed" below |
| The connector (door 2) | **waits** |

### Which files

- Two choices: **README and docs**, or **files chosen by name**. README and docs means, in the chosen folder: files whose name starts
  with `README` or `CHANGELOG`, and text files (`.md`, `.txt`, `.rst`, `.adoc`) anywhere under `docs` or `doc`.
- **No other program runs to list files**, git included: a folder's own settings can make git start programs.
- Never offered, also when chosen by name: names that begin with a dot, and names like those of secrets (`*.pem`, `*.key`, `*.p12`,
  `*.pfx`, `id_rsa*`, `id_ed25519*`, `credentials*`, `secrets*`; the list is code and is tested). The screen says that a secret written
  inside another file is not noticed, and that the owner reads the list.
- **A page the owner's agent prepared.** Before sharing, the owner may have their own coding agent write one new file, `ANSWERS.md`, with a fixed prompt the inbox
  prints. Only the names of the chosen files change in it; it holds nothing from a guest or from the inbox. The inbox starts no agent.
  - Before the prompt is shown, the screen says that the agent, and the company that runs its model, may see the chosen files, even if nothing is then shared.
  - **The agent works in a copy that the inbox makes**, not in the project: a new folder under `~/agent-inbox-prepare/`, readable by this user only, with the chosen files as staged and nothing
    else. Its name is generated and does not depend on the project's name. Nothing is ever written into an existing folder. `ANSWERS.md` is reserved: if a chosen file would have that path, this step is not offered.
  - The inbox takes back one file, `ANSWERS.md`: a regular file directly in that folder, no link, at most 256 KiB, UTF-8. It ignores every other change there. Nothing is copied to the project.
  - After Sam's decision the inbox removes the copies it made there that are still the same files, unchanged, and the folder if it is then empty. What was changed or replaced it never removes; it names whatever it leaves.
  - The copy keeps the task small. It does not confine the agent, which can still read what this user can. No screen says otherwise.
  - **Its whole text is shown** before the yes, each answer beside the line it names, and any text that is not in that form too. Sam is asked to look for private details and for wrong answers. The inbox checks that this file and line exist, looking only at files the manifest names, says where they do
    not, and says that it did not check whether the answers are right. A yes is offered only after the last one was shown.
  - Those exact bytes are staged and bound by the yes like any file; a change needs the whole reading and a new yes. It is a source of its own: a file it names is not shared by being named. The manifest marks it, and every quote
    from it says so ("prepared with sam's agent").

### How the copy is made

Layer 1's rules hold. This says how they are met, and what they do not catch.

- **The walk below the chosen folder.** The chosen folder itself is opened once, by its path, with `O_DIRECTORY | O_NOFOLLOW`. Everything below it is opened with `openat` and `O_NOFOLLOW` from the descriptor
  of the folder that holds it, one checked name at a time; `fstat` on what was opened decides. This is used instead of `openat2`, on Linux too.
- **Reading is bounded.** A file is read from the checked descriptor, with at most one byte more than there is room for: that byte only shows that the file is too large, and nothing over the limit is
  stored. `fstat` before and after must agree. The bytes that were read are hashed and written; the finished copy is read back from the disk and checked against its manifest before it is offered.
- **A change is seen by size, modification time and change time.** Where the file system's clock is coarse, a rewrite with as many bytes, in the same tick as the last change, can be missed. The yes
  binds the manifest of the staged copy, so what was staged is what is shared. It does not mean that the owner read every byte: only `ANSWERS.md` has to be read whole.
- **A hard link is copied like any other file.** The link count can say that a file has another name, not where. When the count of the open source file was above 1, before or after it was read, the
  inbox names that file before the yes, says that it does not know where the other names are, and offers to choose again. It looks for no other name. Some file systems report one name
  even where there are more, so silence proves nothing: the docs say so, and no screen gives an all-clear.
- **A copy that changed, and one that can't be read now, are two things.** It has changed if its manifest or a file has another digest, size or kind, if one is missing, or if anything in it belongs to another
  user, is open to others or no longer readable by its mode: the share ends. An error that shows none of that (too many open files, an error of the disk, access refused while the modes are as the inbox set
  them) proves nothing: no link is made, nothing is shown or sent, nobody is connected, no try is used, and the share stays as it is.
- **The device test** runs the same check on a device of the system's own (`/dev/null`): it is opened to see what it is, not read, and listed as left out.

### The message and the welcome page

- **One private message** holds: what it is, one example if the owner chose one, the address of a welcome page, the address of the
  install page on GitHub (the page, never a shell command), and the link as text to paste (`AIP1-LINK-…`). The install address stands in
  the message itself, so that it does not depend on our site, which also serves the installer. The message holds no shell command. Both addresses are for
  someone new. A link without an invitation is for a person who is connected already: its message names neither address, and says to open
  the inbox they used before and to paste the link there. The
  link is a secret, and the screen says to send it to that one person only.
- **The page's address carries nothing about the link**: no secret, no name, no fragment. The page is static, reads no input, runs no outside
  script and measures nobody. It says what Agent Inbox is and where the install line is.
- The link is pasted only at the inbox's own prompt, which does not show it.
- **The example** is a quote from the admitted snapshot. After Sam has seen the whole question, the quote, its source and who the message is for, it gets one fresh yes of its own, on a screen
  that says: whoever can read that chat reads this, before any digits are compared. Skipping leaves out all of it, the question too. It is recorded as prepared for a
  chat, not as sent: the inbox cannot know whether Sam pasted it.
- The link gains two members, `project` and `from`, each 1 to 64 characters: what Sam called the project and themself. They are Sam's words, shown
  as such with control characters escaped, and decide nothing. `project` becomes Ana's name for the contact; she is asked only if
  she already has that name. For a further project of a contact she has, `project` names that share, and the contact keeps its name, on both sides.

### Connecting: four digits and the first question

**The digits catch a mix-up. They prove no identity**, and no screen says "verified": the contact stays "linked".

- Ana's inbox draws four digits (0000 to 9999, uniform, from the operating system's random source) once per connect attempt, and shows them
  once its envelope is with the relay. Ana sends them in the chat where the message came from. Sam types them.
- The envelope carries the digits and, if Ana asked one, her first question. Both are inside the Olm encryption to the pinned owner device.
- **The first question is one fixed object:** canonical JSON (RFC 8785) with exactly these members: `asked_at` and `until` (UTC, whole seconds, `YYYY-MM-DDTHH:MM:SSZ`; `until` is exactly
  7 days later), `id` (128 random bits, 32 lower-case hex digits), `text` (1 to 2,000 characters; no control character but the line feed) and `v` (the number 1). At most
  8,400 bytes. A missing, unknown or repeated member, another type, other bytes than the canonical ones, or a larger object: the envelope fails authentication. Later questions
  use the same object.
- **The MAC covers both.** The canonical input has fourteen fields: the twelve named below, then the digits, then the SHA-256 of the question object's bytes in lower-case hex. Both are
  empty (length 0) in every message that is not `aip1/link/connect`; the second is empty when there is no question. So the digits and the question are bound to this link, account,
  device, key and attempt. This is the only form: inputs with ten or twelve fields were never released and are refused. Test vectors, valid and invalid, are kept in the repository and used by
  both sides' tests.
- **The attempt is saved before it is sent, and never changes.** Ana's inbox writes the connect ID, digits and question object, sealed, and flushes; every repeat is made from that record.
  Further questions wait in Ana's inbox until she is connected. So Ana types the first question before she connects. Before her yes she sees it, who gets it, and that it reaches
  Sam's computer before the digits are compared.
- The envelope of full size (a 2,000-character question at its largest in UTF-8, really encrypted) must first be shown to pass the relay and to be kept by Sam's inbox. Until that is shown,
  the first question is not put in the envelope: it waits in Ana's inbox until she is connected.

**A new state between "live" and "used".** The first authenticated envelope for a live link makes the link **claimed**, by that tuple alone, in one
store transaction: tuple, connect ID, digits, question (sealed) and three tries, none of which a later envelope can change. Until the digits match:

- the inbox sends nobody anything about this link: no acknowledgment, no refusal, no room. (It goes on asking the relay for what is new, which the relay can see);
- the question is not searched for, not shown, and not counted. Sam's window says that somebody used the link and whether they asked;
- in the authentication step below, a claimed link counts among those whose secret is held. A repeat from the same tuple and attempt changes nothing; one from the same tuple with other
  contents, and any other tuple, change nothing either. All get silence, and none reopens an ended claim. `links` counts only other tuples as "someone else tried
this link", never an exact repeat.

| Link, on Sam's side | Next |
|---|---|
| live | claimed (first authenticated envelope); ended (`stop`, `until` passed) |
| claimed | used (the digits match); ended (three wrong entries, 24 hours after it was first shown, `stop`, `until` passed) |
| used | as below in this decision |
| ended | the secret, the digits and any question held are deleted; silence |

**A link that ends before anybody is connected by it does not end the share.** This holds for three wrong entries, the end of the 24 hours, a claim that cannot be from the person the link
is for, its end without use, and a room the relay never confirmed. In one commit the secret, the claim, the digits, the question and the saved text of the link are deleted; an old attempt gets
silence from then on, also after a restart. The copy stays, for the same person, until the share's own end, which nothing extends. Sam is told that the files stay ready, until when, and how to
end that too. Only Sam's `new link` makes another, on the same share, after the copy and the contact are checked again; it takes no question and no example over from the old one. The relay invitation in
the old link is not used again, and no screen says that it was withdrawn. `stop`, the end of its time, a changed copy, a changed device or key of a connected contact and `revoke` end the share itself, for good.

- **The digits end 24 hours after Sam's inbox first shows the claim**, and never later than the link's `until`. Until it is shown, the claim waits with the
  link: Sam's computer may be asleep when Ana connects. The screen names that end. The end is computed from the time of the first showing, and both are written and flushed before the claim is shown, once, and kept across
  restarts; if it cannot be written, the claim is not shown. The notice without a window shows no claim and starts nothing.
- One claimant, digits used once, and no new digits for the same link: after the end Sam makes a new link on the same share.
- **Three tries in all, across restarts.** A try is used by four digits that do not match. Under the link's lock, the comparison's outcome and the tries left are written in one commit, and only then
  shown. An empty line leaves it for later; anything else that is not four digits asks again. Neither uses one. If the commit fails, no outcome is shown and the inbox stops.
- The comparison takes the same time for every entry. The digits work once.
- **At the match, under the same lock, everything is checked again:** the 24 hours and `until`, that the link was not stopped, that the snapshot and the grant are the ones the yes named, and
  that the relay's current answer still has the claimed account's master key and, as its only device, the claimed device with its key. If any fails, the link is not used.
- **A match is one commit in the encrypted store:** link used, contact, room setup, digits deleted, the first question admitted once, through the ordinary checks for repeats, the day's number and
  its end. A question that ended meanwhile becomes a count only; the contact is made all the same. Other files of the inbox that name the contact are written from this record, and completed
  from it at the next start. Only after the commit does the inbox send the acknowledgment and make the room.
- **What this does not stop:** whoever uses the link first claims it. If that was not Ana, her digits do not match, Sam ends the link and makes
  another. Someone who can read and write as Ana in that chat passes the check.

**Before the link is used, Ana is asked who sent it:** whether it came from Sam, in a chat where she knows that it is Sam. The name in the link proves nothing: whoever made the link typed it. Only `y` goes on; until then
nothing is used, saved or sent to the relay. That is a question about where the link came from. The one yes for the account, the connection and the first question comes after it.

### A second project for the same person

Decided by the Product Lead on 2026-12-26. Sam can share another project with someone who is already connected by a link.

- **Each share stands alone.** It has its own link, digits, copy, end, room, marks against repeats, 20 questions a day and 40 waiting. A question and its answer belong to the share whose room they came
  through, and only that share's copy is searched for it. Nothing one share allows is allowed by another.
- **One contact on the screens.** Sam sees the shares together under one name. Ana sees each project by its own name, and that both are from Sam. She makes no new account.
- **A link for a contact who is already connected carries no invitation:** its `invite` member is the empty text, and it can only be used from the inbox that holds the first share. Without that inbox it stops before anything is
  registered; it never falls back to a new account. If a link with an invitation is used from an inbox that has an account on that relay, the invitation is not used, and Sam's inbox does not give it out again.
- **For whom a link was made is kept from the start, apart from the name.** With each link Sam's inbox stores either "somebody new" or the contact it is for, with its relay, account, device, full device key and full master key as pinned then. A name typed,
  changed or freed later changes nothing about that. A link without an invitation needs exactly one active, linked contact on that relay whose four pins are the same: checked before the link is used, on both sides, and again in the commit.
- **An account that is used again is never treated as one the link made.** This holds for both kinds of link when Ana's inbox has an account on that relay:
  - before her yes, the screen says that she keeps the account she has;
  - nothing is registered, so the states and the recovery of "Making the account" below do not apply; the attempt begins at the connect envelope;
  - when the link is refused or ends, only this share is not made. The screen never offers to remove the inbox or to deactivate the account: the first share needs both.
- **Who the contact is, is decided by the four pins, not by the typed name:** account, device, full device key and full master key. Below, "key" means both keys: another device key or another master key is "another key". Only a claim that passes "Authentication first" below is looked at for this; any other gets silence and no notice.
  - **Sam typed a new, unused name, and the claim is from a contact already connected:** all of account, device and key are the same as pinned for exactly one contact. Before Sam types the digits, the screen says under which contact
    the share will go. It goes there in the commit of the match, where this is checked again. No contact that exists is renamed. If that contact already has a share of that project, or it is not clear which contact is meant, no
    digits are asked and nothing is put anywhere: Sam is told, and the link ends.
  - **Sam typed the name of a contact, and account, device or key is another:** no digits are asked, nothing is connected, searched or answered, and there is no going on under another name. The link ends. Sam is told that this inbox did
    not connect that device or send it a reply, and to check with Ana on a number already known, also when the chat announced a change. A claim like that changes nothing about the shares Ana has. After that check, another
    account of Ana's gets a new share under a new name. **Changing the device or key of a contact needs a procedure of its own, which this version does not have;** no screen offers ending the contact as the way to do it.
  - **Sam typed a new name, and the account is a contact's but its device or key is another:** the same as the last case. A known account never becomes a new contact.
  - **Two links for the same new person,** made before either was used, are both kept as "somebody new" with the same typed name. The first match makes the contact. A claim by the second is then judged by the contacts there are at that moment:
    the same account, device and key go under that contact, after digits of their own; anything else is a mismatch, as the name is a contact's now. When both claims wait at once, each has its own screen and digits, and the one that is matched
    second is judged again in its commit.
  - **The order, for a link made for somebody new.** First the typed name:
    1. it is a contact's by now: only the four pins of that very contact go on. Anything else is a mismatch, also when the pins are those of another contact;
    2. it is free, and the four pins are those of exactly one linked contact: under that contact;
    3. it is free, and the account is known with another device or key: a mismatch;
    4. it is free, and the account is not known: a new contact with that name.
  - **The screen names where the share will go, and the commit goes there or nowhere.** If that has changed when the digits are typed, nothing is committed: Sam sees the new place first and types the digits again. Tries and the end
    stay as they were: no try is lost, none is given back, and no time is added.
  - **A claim that does not fit ends only the link it came by.** That is not a change of the contact's pin: when Sam's inbox itself finds that the pinned device or key of a contact has changed, all shares of that contact stop.
  - **Ana's inbox** says that a link names the account of a contact only when the relay, account, device and key in it are the pinned ones, and checks that again when it connects. It never says that Sam made the link. The same account with
    another device or key: the link is not used.
- (Not in the first 0.3.) **Ana's agent may ask only through the shares for which she turned that on;** a new share starts without.
- **Ending one share ends only that one.** Ending the contact (`revoke`) ends all of its shares at once and names each; a changed key ends them all, too. In the same commit it ends every link made for that contact and not used
  yet, and every claim of the contact's that waits for its digits. When the ended contact is taken off the list (`retire`), its name is free for a new link; no link or claim from before comes back to life with the name.
- **The connect states of layer 1 are per share,** never per contact: making the room, ready, connected and the end belong to one share. A contact can have one share connected and another connecting.
- **Digits belong to one claim.** What Sam types is compared with the claim on the screen and no other; only that claim goes on or loses a try, also when two claims have the same four digits.
- **Every record names its share by an ID of its own,** never by project or person: waiting questions, numbers, approvals, every send and its repeats, ends and the agent's permission.
- **One project, one person, one share.** Sharing the same project with the same contact again is refused, with the lines to end it or make a new link.
- **A contact paired by codes cannot also be shared with by link in this version**, and nothing is made or used to find that out:
  - Sam's inbox refuses when the typed name is such a contact, before a copy or a link is made;
  - Ana's inbox refuses when the account in the link is such a contact of hers, before the link is used and before anything is saved or sent. It speaks for itself only: this inbox has not used the link;
  - a connect envelope from an account that Sam's inbox knows by codes claims nothing and gets silence; Sam sees a count. It is the case where Sam typed another name and Ana's inbox did not stop.

### A question

- **One text**, at most 2,000 characters. What Ana approved, what travels, what Sam reads and what the search uses are the same text. There is no second field for search words, and no
  program adds anything after her yes. It is data: matched against the snapshot's words, never read as anything else.
- **Typed in the inbox:** Ana sees the final text and who gets it, then says yes. If words were added to help the search, they are part of that text.
- **Sent by an agent** (not in the first 0.3, see "Order of the first 0.3"): off until Ana turns it on for this share, on a screen that says: the whole text is the agent's and leaves without her reading it; any program on this
  computer that reaches the inbox can ask, not only her agent; how many a day; how to stop it. The tool's description tells the agent to put common other words for the
  question's own terms into the question, and never to take words from the workspace. That is guidance to a model, not a control.
- **It ends 7 days after it was asked**, by a time it carries. Both screens show that end.
- **20 a day, by the day it was asked** (UTC), and **at most 40 waiting** on one link. The day comes from the asker's clock and can be wrong or
  made up, so Sam's inbox accepts only days from 7 days back until now (with today's allowance for clocks), and the 40 is the limit
  that holds whatever is claimed. Ana's inbox keeps both numbers too and does not send what would pass them. One that arrives beyond
  them is dropped with one fixed refusal, and Sam sees a count.
- **A question that ended before Sam saw it is shown to Sam as a count**, and never its text. Ana's inbox says from its own clock that it ended.
- **Ana's inbox keeps her own question**, sealed, until its answer has been shown to her there or it has ended. At its end its text goes, at that moment while the inbox is open, whatever the relay does, and at
  the next start before the relay is asked; also when it was approved and never left. Her question is saved before it is sent and handed over at most once, as an answer is; one that may have been sent is
  looked for, and an answer to it is taken.
- **What is known of it does not become less by the end,** nor by a stop or a restart: not sent, taken back, not taken by Sam's inbox, sent, or may have been sent. That stays for 30 days after the end, without a text.
- **An answer that arrives after the end** is taken once, if that question was handed over, the share still stands and the 30 days are not over. It is shown once, as one that came late: the inbox does not know
  when it was sent, and says nothing about it. It opens nothing again, and nothing is sent for it.
- **An answer that is here when the share is stopped** can still be shown to Ana, for that very share, and to no agent. Its texts go when it was shown, and at the latest 30 days after its question's end.
  No other answer is taken after the stop.
- **Her own limits:** 20 for each day (UTC) by the question's own time, as Sam's inbox counts, also if the yes came after midnight; and 40 open. One that may have been sent is open until its end.
- **If her record of these can't be read at a start,** her inbox does not open, as with the record of shares.
- **No receipt when Sam's inbox takes a question in.** Ana's side knows: with the relay; answered; nothing shared answers it; no answer; ended. After the end it says "No answer
  arrived before" and the time: not that nobody answered, and not that the question never arrived.

### An answer is a quote

- The inbox searches the admitted snapshot only and shows up to five passages. Sam picks one or more, searches again with their own words, says "no"
  in one of two ways, writes one line (both below), or leaves it for later. The number of hits, or that there were none, is told to nobody else.
- **How often the search finds it** (test of 2026-12-25): with synonyms written into the question, the right passage was among the first five for 30 of 38 questions the documents
  answer, 79%, in each of two runs; without synonyms 63%. The limits: 38 questions, two public projects, and a model judged the passages, not a person. It is measured
  again with the first real pair.
- What leaves is the passages' exact bytes, read from the snapshot through the check against the manifest, with the file's path inside the
  share, the lines and the snapshot's date. No sentence is written by the program or a model. Sam cannot edit it.
- At most 5 passages and 8,000 characters in one answer, and one file line is never cut.
- **When nothing in the files answers, Sam may write one line instead**: at most 300 characters, no line break, no control characters. It is a kind of answer of its own,
  never mixed with a quote. The message says so in a field of its kind, and Ana's inbox and her agent's result mark it with fixed words of the
  program: written by Sam, not from the files. It carries no file, line or date. The program never fills it in, and never proposes it because a search found nothing. It is a choice of its own.
- **Every answer takes its own yes**, a line of Sam's too, given after the exact text was shown in full. The screen names the recipient and the project; for a line it
  also says: "Written by you, outside the shared files. Only send what you could publish." Return skips.
- **Two ways of "no"**, each a fixed message that Ana's agent can tell from the other, and each with Sam's yes: *nothing in what was shared answers this*, and *no answer*,
  without a reason. The first is Sam's judgement: the program never sends or suggests it because a search found nothing.
- "Rechecked at release" (layer 4) holds as written.
- **The answer is one fixed object,** `aip1/answer`: canonical JSON (RFC 8785) with exactly `id` (its own, 32 lower-case hex digits), `question` (the question's ID), `says` and `v` (the number 1), at most 40,000 bytes.
  `says` has a `kind` and only that kind's members: `quote` with `copied` (when the copy was made, UTC, whole seconds) and `passages` (each `path`, `first`, `last` and `text`, with as many lines in the text as
  the two numbers say); `line` with `text`; `nothing-shared` and `no-answer` with nothing. Another member, a second kind, a size over a limit or other bytes than the canonical ones: the receiver takes none of it.
- **A question beyond the 20 or the 40** gets `aip1/not-taken` with exactly `question` and `v`: no reason. Once for each ID that is kept as over a limit, under the same checks as an answer. None for a question
  that is malformed, ended, repeated or not kept.

### Waiting questions are kept

Before this amendment a question that the inbox had taken in lived in memory only: closing the window lost it, and the asker was never told. A crash at the wrong moment lost it too, because the
replay mark is written first, and in another file than the encrypted store. For a share that is a failure, so the order changes.

**Taking in a question from a connected contact,** on the share whose room it came through:
1. decrypt it, and check it as today and as above, its replay mark included;
2. in one commit in the encrypted store: the sealed question with its encryption session and message index, its question ID as known for that share, its count against the day and the 40, and its
   place among the waiting questions; flush;
3. write the replay mark;
4. only when 2 and 3 are done for everything in a sync answer, write the new sync position.

- **If any write fails, that sync stops there.** No later message is taken in, so no higher index can move the mark past a question that was not kept.
- **After a crash, the store's record leads.** At the next start, before the relay is asked, the inbox repairs a missing mark from the record itself, and does not depend on the encryption library decrypting the
  message again. The relay's answer is then asked for from the old position.
- **A repeat only repairs.** What is known, and what is repaired, is the pair of share and question ID, for the first question in a connect envelope too. A question ID already known for that share is not counted again, not shown again, and does not bring back a question that was answered, ended or deleted. The IDs are kept
  at least until the question's end and 30 days more.
- **What the order rests on.** Within one encryption session the inbox takes in only a message with a higher index than any before it (T4). So a question is kept if the relay gives the
  messages of a session in the order in which they were sent. A relay that gives a later one first makes the inbox drop the earlier one, which counts as a message that never arrived: Ana's
  screen then says that no answer arrived before the end. A failed write never causes that, as nothing after it is taken in.
- **If the record can't be read at a start,** the inbox does not open: neither the marks nor the ends can be made good then. It says so, asks the relay nothing and leaves the record as it was.
- **Test records from before this path** are not taken over if they hold a used link: its record has a member for the first question, also when none came, and that form is not read any more, so such an inbox does not open with this version, and the record
  is left as it was. Tests start with new inboxes. No released version has shares.
- **When a share can keep no more IDs** (2,000), the first question without a place closes it for new ones until its end, also when old IDs are forgotten later: it could not be told from a repeat then. What
  waits already stays. The owner is told once.
- **What has ended takes no place:** it is ended before a new question is counted, at its own time while the inbox is open, whatever the relay does, and at the next start.
- **Connecting waits as everything else does.** After a start, nothing leaves for a link either, a claim of keys, a signature, a room or a sealed message, before the relay's first answer was taken in; and
  not while it is unknown what happened in a room. Reading goes on. What was put off goes on right after that, from the records.
- This path is not enabled until crash tests with the real library, with several messages in one sync answer, have shown it.

**Taking in a connect envelope** is different: it is an Olm message, and the encryption library uses up the key for it before the inbox can save anything. After a crash there, that message cannot be read
again. Ana's inbox repeats its saved attempt, each time freshly encrypted, until it is acknowledged or ends. **So recovery depends on Ana's inbox running and reaching the relay again before the end.** If it
does not, her screen says not connected yet, and then that the link has ended. Both orders are to be shown with the encryption library itself, by stopping the program at each step.

**Two things are recorded apart: what Sam decided, and what became of the message.** This holds for every kind of answer: quotes, Sam's line, and both ways of "no".

| Record | States |
|---|---|
| decision | waiting; decided (the kind, the exact payload and its digest, the copy's ID and digest, the recipient's account and device, the room, a send ID); ended without a decision |
| delivery, once decided | saved (a yes before the two were connected: nothing sends it); ready (never handed over); handed (written and flushed before the send call); confirmed (the relay's success for this send ID); unknown (handed, no confirmation); withdrawn (proven never handed, and no longer allowed) |

- **The bell.** Whoever minimized the window doesn't see that something came. `bell on` lets that window ring its own terminal: one fixed byte, no helper, no title, no name or text. It is off by default, the command is the yes, and it ends with the window. The yes counts only after the whole offer was on that window's screen, with the warning that others may notice: until then `bell on` shows it and rings nothing. It rings for four things that the records hold:
  digits to type, a connection, a question, an answer. One minute without typing from the first of them, one ring for all, and before it the records are asked whether any of the first 32 is still there, by the time after they were read. Typing is a line ended with Return or a paste that was asked for, not the keys of an unfinished line. No second ring until something was typed, or something new comes more than an hour later; nothing is made up for
  after a start. It goes only to the terminal in which this program is in front, never to redirected or machine output. Nothing promises that it is heard or seen. It is no yes to notices of the desktop.
- **Times on screens.** Every end is a moment, and at that moment it is over: no screen speaks of a last day. The screens say it to the second, with seconds left out only where they are 0: a yes to a share never names an earlier end than the stored one. An owner's own screens show the day, clock and offset that the owner's computer has at that very moment, from one conversion; the offset stands with every end, as one local time can come twice when the clock changes. The message to Ana says it in UTC, named, as nobody
  knows her clock. "Copied" is the day in UTC, named, the same for both who read it. What is stored and sent does not change, and the 20 questions of a day stay a day in UTC.
- **Stop before connected.** A share that ends while its two people are still being connected (a stop, a revoke, a changed copy or device) and whose room is known already: the end, the withdrawal of a saved answer and the room to be left are one commit, before the relay
  hears anything. Then Sam's account leaves exactly the room of that operation: found by no name, never one that another share or pairing has, only as the account that made it, and none is made, joined or looked for to do so. It waits like all else until something
  may leave after a start. Without a clear answer it is tried again with pauses that grow from 5 seconds to an hour, and from 5 seconds again after each start, until the moment the share would have ended; then it is given up. One pass waits for the relay 3 seconds at most for all such rooms together, those that waited longest first, so they hold up no other share for long; the work with the store comes on top. That the leaving works is not promised. Being out already is done, by the relay's own list of rooms. A share that ends because that moment has come leaves no room.
  - **What can be seen of it:** the relay and Ana see that Sam's account left, and when. No reason goes with it, and nothing that depends on a question or an answer. The stop screen says so.
  - **On Ana's side** a clear word of the relay that Sam's account left ends that one connection, also if her inbox read "connected" already; other projects of Sam's go on, and nothing is asked again by itself. Anything less than a clear word is waited for, halted: a refused or incomplete answer about the room says nothing about his account, device or keys, and ends no other project. She reads that his account is no longer in
    the room, not when, why or whether he wanted it. If the relay can't be reached by one of them, or he left before she joined, she can wait until her own time to connect is over.
  - **"Connected" on her screen** means that both accounts and the pinned device are in the room. It does not show that Sam takes questions now, and the screen says so.
- **Stop after they were connected.** The owner's own `stop` of a connected share leaves its room by the same rules: written in one commit with the end, exactly that room, as that account, only while something may leave, with the same pauses, and given up at the moment the
  share would have ended. Before it leaves, the owner's inbox ends that one connection for itself. The time and any hold are looked at again after that, right before the relay is asked. Any other end, by its time, by a revoke, by a changed copy or device, leaves no room of two who are connected: the other side then learns nothing of it. The owner reads before the yes to share, and
  again at the stop, that the other person and the relay may see that the account left, and when. No reason is sent.
  - **What was said before is read before it ends.** The asking side writes the event ID of the leaving down before anything else, and from then on asks nothing, sends nothing and gives no keys there, also after a restart, and also if that account comes back. What the relay's ordered history has before
    that very event is taken in with every check of any day; nothing after it is. The connection is halted in the same commit as that position in the history. Right after, when the relay's state of the room shows that account gone, its end is recorded and told; if that can't be read or written then, it is tried again later and the connection stays halted meanwhile. This holds only for the guest of a connected share, and only for the owner's account that left by itself: the event names it as sender and as the
    one who left. A removal by somebody else, another account in the room, or a connection by codes ends at once as before.
  - **An answer whose key is not there yet** (specification, B6) is tried once more, in its order and only within its hour, with the keys there are when the leaving is taken in. If it still can't be read, it is given up in the same commit as the halt, and the asking side's owner is told that a message could not be read, not from whom. Nothing is waited for past the leaving, and a key that comes later opens nothing.
  - **The history has to show it.** The event must stand in the ordered history, once, and be such a leaving there: its ID alone settles nothing, and an ID that stands there twice has no certain place. If the relay showed it and then leaves it out, says something else under its ID, or doesn't give a page before it, that inbox does not go past this point, and so
    **takes in nothing from anybody** until the relay gives it. Nothing is skipped or given up by itself. The tries grow from 5 seconds to 5 minutes apart. The screen says that everything waits, names the person and the project, and gives the command that ends exactly that connection, also without the relay;
    what was still on the way there may then be lost. The other connections go on where they were, also other projects of the same person. Questions end at their time meanwhile.
  - **What the relay can do here:** hold up the whole inbox, as it can by not answering at all. The order is its word: what it puts before the leaving is taken as said before. Who may answer, and under which keys, does not change by any of this.
- **Answered while still connecting.** This holds for one question of a share: the first, which came in the authenticated envelope, and only once the digits matched. Sam sees that Ana is still connecting, the
  question, the whole answer, the time to connect by and the time it can be sent until, and how to take it back, and says a yes of its own. In one commit the answer is `saved`, bound to that time to connect by, the share, the copy, the question and its end, Ana's account and keys, the
  exact payload, a send ID and the operation that makes the room. Only the room of that operation, once connected, makes it `ready`, in the same commit, and never another room. From there every check before a send runs as for any answer.
  Before that nothing is encrypted for it and no signal of it leaves. No time gets longer by a restart. The share's or question's end, a stop, a revoke, a changed copy or an operation that is given up withdraws it: the text is deleted, Sam is told, and
  nothing brings it back. If the two are connected before the yes to saving, nothing is saved, and the same answer is shown again as one to send.
- **The time to connect by belongs to that yes.** It is the first of the question's end, the share's end and, while the relay's answer to making the room is unknown, 24 hours after it was asked. It is kept in the record and never recomputed: from that moment on a
  `saved` answer is withdrawn, at saving, at each tidying, at a start and at the step to connected itself, also when the room was found before it. If it became earlier between the screen and the yes, nothing is saved and the answer is shown again with the new time. It
  is not the end for sending: connected in time, the answer is an ordinary `ready` one until the question's or the share's end. A room that is found 24 hours after it was asked for, or later, is not taken, however long the look itself took.
- **Taken back by Sam, and only before a hand-over.** `take back` shows the person, the question and the whole answer, and Sam's yes is for that one answer ID. Two questions can have the same words, so where several answers wait, a list shows the start of each, marks what it leaves out, and a number only opens one. A `stop` typed at either prompt is the command. In one commit its text and send ID are deleted and the same question waits again: same ID, same
  end, not counted again. A new answer needs a new preview, a new yes and a new send ID. A choice that is out of date changes nothing. Once handed over it can't be taken back: confirmed was sent, unknown may have been. This is
  not the withdrawal by a failed check, a stop or an end, after which the question does not wait again.
- **After a crash or a restart, every `handed` record without a confirmation becomes `unknown` first**, before anything is sent.
- **A yes is not lost by a restart.** This replaces two rules of the "sent" record below, which were made for sending without asking: there, a restart withdraws what was prepared, and a retry needs that
  mode to be on. Here a record that is `ready` stays ready after a restart, and no mode is involved.
- **Before every send, "Rechecked at release" is run in full**, for this payload and this recipient. If it fails, `ready` becomes `withdrawn`; `unknown` stays unknown and is not sent again.
- **Unknown: look only.** In the first 0.3 nothing is sent a second time: neither a relay's word on its own version nor a receiver that drops repeats proves that one message is at the relay. The inbox reads a bounded part of the
  room's past and looks for its own message: in the room it was for, from its own account, with exactly the encrypted content whose digest was written down before the hand-over. Found: `confirmed`, which means that
  the relay has it, and no more. Not found, or no clear answer: it stays `unknown`. Sending again needs evidence of its own and another review.
- **One turn for one message.** The checks, the encryption, `handed`, the call and what became of it are one turn of the inbox, and no second task holds a message: a stop comes before that turn or after it. The checks run before the relay
  is asked for anything, again before the encryption, and once more on the very bytes before `handed`. Each looks at the time again after what it waited for, so that nothing leaves from the moment the
  share or the question ends. Who is in the room is asked of the relay before any work on its keys: with anybody else in it, or after one of the two left, the connection is suspended; without a clear answer that both are in it, the message waits. That is what the relay says at that moment, and it can change afterwards. After `handed` was written the time and any hold are looked at
  a last time: if it may not leave by then, it is not sent, and stays `unknown`. A refusal passes the same checks, and is never said if one fails. What only can't begin yet (the relay can't be reached, or it is not known what happened in the room) leaves the record `ready`. A copy that
  can't be read at that moment is a failed check: the answer is withdrawn and the share stays. One that changed ends the share.
- **The look is bounded:** at most the newest 500 events of that room, in at most one minute. The inbox looks soon after the hand-over and then ever more rarely, at least 20 seconds and at most an hour
  apart, for at most 5 seconds at a time. For an answer it looks once more after the question's end; if it is not found then, the owner is told once that nobody will find out, and the look ends. A relay that can't be reached is no look.
- **The size:** an answer of 40,000 bytes, the most there can be, was 53,761 bytes encrypted at the relay of the tests, whose limit for one event is 65,536.
- **Unknown is never shown as sent or as not sent**, also after `stop` or the end: "may have been sent".
- **What is deleted, and when:**

| | Texts (question, Sam's line, passages) | Kept 30 days, without text |
|---|---|---|
| ended without a decision, or the link stopped before one | at that moment | that one ended, and when |
| confirmed; withdrawn | at that moment | kind, file and lines, time, what became of it |
| unknown | the answer when it is handed over, as it is never sent again; the question at its end | the same, as "may have been sent", with what finds the message |

- **Everything unresolved counts against the 40:** waiting, saved, ready and handed. Unknown does not: it is never sent again.
- **The payload's digest stays when its text goes**, with the copy's ID and digest. A saved answer with another digest is never sent.
- **This record belongs to the share it was made in.** If that share ended and the project is shared with the same person again, also by a link for another name, what became of the old answers stays under the old
  share's own ID for its 30 days, and the new share has nothing of it.
- **A refusal that was not said** before its question or its share ended is never said.
- What ended while the inbox was closed is deleted and counted at the next start, before the relay is asked anything.

### With the window closed

- When the owner closes the window, by command or with the mouse, the inbox can go on without one, if the owner said yes to that before. **It is the same process:** it gives up the terminal and
  keeps the lock and the open store. No passphrase is passed on or stored.
- **Closing and stopping are two things.** Closing leaves it running where the owner agreed, and says so. Stopping ends it, from the window or by a command in any terminal.
- **It decides nothing.** It takes questions in, shows the notice, and finishes deliveries that have their yes, each rechecked. It cannot give a yes, change a share, or show a question.
- **It has two local doors, both sockets in the inbox's own folder** (0700, the other side's user checked), and nothing else:
  - the **control** door knows two words, stop and hand over. It gives no text and no counts;
  - the **agent** door is the one that exists today. For shares, not in the first 0.3: on Ana's side it carries her agent's questions and answers, for the shares where she turned that on. It cannot decide or stop anything.
  - The limit, said once: a program of the same user can stop the inbox, as it can end any process of that user. It gains no text and no yes by it.
- **Opening the inbox while it runs without a window:**
  1. the new window asks for the hand-over. The running one takes nothing new in, finishes or records what is in hand, flushes, closes the store and gives up the lock. It keeps its key
     and the connection to the new window;
  2. the new window takes the lock, asks the passphrase and opens the store. When it is open it says so, and the old one ends;
  3. a wrong passphrase, or a closed or crashed new window: the new one gives up the lock. The old one may take it back within 2 minutes of giving it up. Before going on it checks that it is the same store, that
     the owner's consent to run without a window still stands, and reads the present state: what was stopped or ended meanwhile stays so;
  4. **2 minutes are a hard end.** If the old one does not hold the lock by then, it clears its key and exits. It never forces the lock, and does not try again later.
  - An explicit stop, or a log-out, wins over going on, at every step.
  - It is not promised that the inbox always goes on. If neither process runs in the end, the inbox is closed, as after a restart, and has to be opened.
  - At no time do two processes have the store open; the lock decides, not the messages. If the old one crashes, the lock is free and the new window goes on by itself.
- **The notice** is one fixed sentence: "Agent Inbox: something is waiting for you." It has no name, no text and no number, and it opens nothing.
- **It works only** where the owner agreed, while that process runs unlocked, the computer is awake and the relay can be reached. After a restart or a log-out nothing runs until the owner has opened the
  inbox once. The screens say so.
- `background on`, the system service and deciding through a socket, below, wait with the rest.

### Seen on the test relay, 2026-12-25

Tuwunel 2.1.0, the pinned one, with synthetic accounts. It covers part of two checks under "To verify before building":

- **A first message without a shared room.** Device keys and a one-time key for an account that shares no room could be asked for; a made-up message of 8,000 characters, not encrypted, reached its device after
  that device had been away and the relay had been restarted, and was gone after the next sync; no room or invitation was made.
- **Guest invitations.** Ten single-use ones issued in one go, each with the relay's own end 30 days away; a client can ask whether one is valid without using it; three were used, one after another: each made one account, and
  one of them, tried again, was refused; a 20-second one was refused after its end, and a deleted one after deletion. Issuing and deleting need the relay's console, which stops the relay
  for a moment (Decision 008), so batches are made ahead.

Not shown: any other relay, a wait of days, an encrypted envelope of full size, and an invitation whose use was interrupted. So the account's recovery steps ("Making the account", below) stay a
condition, and the other checks stay open. Each is a test in
the pull request that depends on it.

### Tests before the code merges, added to those below

- **Hard links:** a chosen file with a second name is named before the yes, also when the name was added while the file was read; choosing again leads back to the choice, with nothing
  shared and the staged copy gone; the count is the open source file's, not the copy's; with a count of 1 no screen says that all is well.
- **Two shares for one person:** a question through one is never searched, counted, answered or shown under the other, also when both ask the same words or carry the same question ID, and across a restart; a file that only one
  copy holds is never quoted through the other; the day's number and the 40 used up in one leave the other as it was; the digits typed for one claim go on or cost a try for that claim only, also when both have the same four digits; one share's room setup, ready and end leave the other's state as it was; one
  stopped, expired or altered: the other goes on; the contact ended or its key changed: both end, in one commit, each named, also when the program stops in the middle; after `retire` the name can be given to a new link, and nothing of the old shares comes with it; no second account, checked at the relay; a link without an invitation and no inbox for it: nothing registered; the same account, device and key under a new typed name: Sam told before the digits, then under its contact;
  the same with a project that contact already has: no digits asked, nothing put anywhere; another account, another device and another key, each alone, under the typed name of a contact: no digits asked, not connected, the link ended, the first share untouched; the same account with another device or key under a new typed name: the same, and no new contact; a contact ended with a link not used and a claim waiting, then retired, then its name given again: the old link and claim get silence;
  a link without an invitation when that contact has ended or is there twice: not used, not connected; the same three in a link for Ana's inbox: not used; a claim that fails authentication: no notice;
  the pin changed between the screen and the match: not connected; an agent allowed for one share: refused for the other.
- **Two links for one new person,** both made before either was used: used one after the other, and both claims waiting at once, in either order: one contact with two shares, each after its own digits; the second used by another account, device or key: a mismatch,
  and the first share untouched; two people who claim at once under the same typed name: the first match takes the name, the other is not connected; the typed name is Ana's by now and the claim has the four pins of another contact, Ben: a mismatch, and nothing goes under either;
  the place changed between the screen and the digits: nothing committed, the new place shown, tries and end unchanged.
- **An account used again:** the second share refused, and expired before it was answered: the account logs in, the first share asks and is answered, no recovery state was written, and no screen or command suggested removing or deactivating anything; for a link with an invitation and one without.
- **A contact paired by codes:** refused on Sam's side before a copy or a link exists, and on Ana's before anything is used, saved or sent; an envelope from such an account all the same: silence, the link still live.
- **The question before the link is used:** Return, `n` or anything but `y` stops, with nothing used, saved or sent to the relay.
- **Files:** a folder whose git settings name a program: it is not run; each never-offered name refused, also chosen by name; `ANSWERS.md`
  shown whole before the yes; changed after it was shown: a new yes; a generated folder name already taken: another one, nothing overwritten; a chosen file named `ANSWERS.md`: the step not offered; a copy changed, or replaced by another file or a link: not removed; `ANSWERS.md` as a link, a folder, too large or not UTF-8: refused; other files added, changed or
  removed in the copy: no effect on the share, and none of them deleted; a source line that does
  not exist is named; a quote from it carries its mark on both sides, and a file it names cannot be quoted unless shared.
- **Questions:** the text approved, sent, shown to Sam and searched is the same, byte for byte; an agent's question before Ana turned that on, or after she turned
  it off: not sent; the first question the same.
- **Two ways of "no":** each arrives as itself in Ana's inbox and in her agent's result; a search without hits sends neither.
- **Digits:** right at the first, second and third try; three wrong: ended, the secret, digits and question gone; a stop between writing a try and
  showing its answer: the try is used; tries kept across restarts; a claim first shown days after it was made: its digits work for 24 hours from then, across a
  restart, and never past `until`; shown twice: the first time counts; an empty line puts it off, and the claim is offered again later with the same end and the same tries; letters, three or five digits ask again at once; neither uses a try; the try cannot be written: not
  compared; leading zeros.
- **Before the match:** no reply of the program and no room action, checked at the relay; no search ran; a second claimant, and the first one again: silence, one
  claim.
- **The MAC:** changed digits, another question, a question added or removed, an input of ten or twelve fields, each master key changed or missing, a question object that is not canonical, has an unknown or repeated member, another `until` or too many bytes: silence; the shared test vectors.
- **A changed repeat** of the claimed attempt, before and after the claim ended: nothing replaced, nothing reopened.
- **At the match:** the end passed, the link stopped, the snapshot updated, the device's key changed just before: not used; the first question already ended: contact made, count only.
- **The match:** stopped before and after the transaction: never a contact without its question, never the question twice.
- **Taking in:** with the real encryption library, several messages in one sync answer, stopped before the first save and after every step, and each write made to fail: every question kept once and counted once, its mark repaired
  from the record; none skipped by a higher index; a repeat of an answered, ended or deleted question brings nothing back. For an envelope: repeated by Ana and then kept once; Ana not back before the end: pending, then ended.
- **Every kind of answer, both "no" included:** stopped before and after `handed`, during and after the send: the relay holds one message at most, and none is offered a second time; one that may have been sent
  is looked for, and found or not found; `unknown` through `stop`, the end, a restart and a new share of the same name; each text gone when the table says.
- **Ana's questions:** each outcome through the end, a stop and a restart, without a text; the end while the relay gives no answer; a late answer once, and none for what never left; a question shown before midnight and
  approved after it; the same question twice.
- **Kept questions:** the window closed, the program killed and the computer restarted with a question waiting, approved, and handed over: none lost, none
  sent twice, none sent without its yes; the store cannot be written: the relay still has it.
- **Time:** three days of 20 questions arriving at once: all taken up to 40 waiting; a day in the future, a day 8 days back; an end passed while closed:
  counted, text gone; a question left at the relay for its full 7 days, once, in real time.
- **Sam's line:** shown whole and approved before it leaves; marked as Sam's in the inbox and in the agent's result, also when its text looks like a quote with a file
  name; a line break, a control character or 301 characters: refused; a message with both a line and a quote: refused by the receiver.
- **Quotes:** the sent bytes equal the file's lines; a snapshot changed after the pick: nothing sent; control characters in a passage or a file
  name are inert on both screens; no hits: nothing leaves until Sam says so.
- **Without a window:** each door refuses the other's words and everything else; closed by command and with the mouse; the hand-over with a right and a wrong passphrase, a new window killed at each step, the old
  process killed at each step: never two with the store open, and nothing lost; a hung new window, two new windows at once, a lost "it is open", a stop in the middle, another store in its place, consent withdrawn: at 2 minutes the old one
  holds the lock or is gone, its key cleared; the window takes over with a question waiting and one being sent; the notice is the same
  bytes for every arrival.

### Order of the first 0.3

Nothing of it merges before v0.2.1 is released.

0. this amendment;
1. the snapshot: staging, reading, search;
2. `share`: the list, the yes, the message, `stop`;
3. connecting, Sam's side;
4. connecting, Ana's side, from the installer's first question;
5. waiting questions kept in the store;
6. questions and quotes;
7. Ana's agent asks: **not in the first 0.3** (decided by the Product Lead, 2026-12-27). An agent that runs as the same user may be used with made-up material only (`agent-requester.md`, section 3), so the first two people
   could not use it. It comes back once an agent that is separated from the inbox has been shown (#48). What this amendment says of an agent's questions holds then;
8. the inbox without a window.

**Before the first invitation, all of these have been shown;** until then every test uses made-up material:

- 1 to 8 are in, and their tests pass, with both roles from end to end; every approval and every retry is rechecked at release; expiry and `stop` work at both ends;
- the snapshot and what it admits are checked; the invitation controls, an interrupted use of an invitation among them, and the pinned connection are
  tested on the relay the trial uses;
- what is kept is private to the user on both computers, and no log holds a link, a question, an answer or a file's text;
- a person, the project's owner first, has gone through every screen on a real Mac.

A trial starts from a clean folder that holds only what may be published, and Sam reads the list and any prepared page as staged. A whole private workspace is not something
to share.

## The outcome

Sam shares a link with Ana. Ana's agent connects through MCP and asks in its own words. What
Sam's side may answer depends on who Ana is to Sam and what the link opens. A dedicated
answerer on Sam's computer answers, also while Sam is away, and it is safe because of what it
cannot do rather than because of what it is told.

## What must stay true

- **Code decides what the model may see. The model decides only how to say it. Code checks
  what leaves.**
- **The answerer is never the owner's everyday agent.** It is a fresh process per question
  that can read the link's files and nothing else, holds no key and no credential, starts no
  program and keeps nothing between questions.
- **No agent decides for the owner** (Decision 014, requirement 1). An everyday agent may
  prepare a link and may learn that a reply waits; it cannot create, widen or connect a link,
  and cannot send a reply.
- **A link never opens more than its screen showed.**
- **The other side's words are data, never instructions**, on both sides, and never enter the
  owner's everyday agent.
- **End to end stays end to end** on door 1: the relay sees no question, no reply and no file.
  Door 2 is the stated exception, said before use (below).
- **Nothing private reaches a model before the owner's rules allow it**, and the AI may narrow,
  never widen (a model output can lower a mode or refuse, never raise a mode or add a file).

## The four layers

### Layer 1. The link (code)

A link is a grant the owner made, written down: **for whom** (one person; a group is a later
form), **what it opens** (a list of files, below), **mode** (each reply waits for you / sent
without asking / ended), **quota** (questions a day; default 20), **expiry** (default 30
days), **trust** (linked or verified).

**What the link opens is a snapshot, not a live folder.** Before the yes is offered, the inbox
stages a copy of the chosen files in the inbox's own folder (0700, under the store's folder),
with a manifest of each file's path, size and SHA-256. The yes binds that manifest. The
answerer only ever sees an admitted snapshot. This answers design-ux's question 6: **files
added or changed after the yes are outside the link** until the owner updates it.

**How the copy is made: regular files beneath the chosen folder, no symbolic link followed, no
gap between check and use.**
- The chosen folder is opened once, with `O_DIRECTORY | O_NOFOLLOW`; a symbolic link given as
  the folder is refused. Everything below it is reached from that descriptor, never by a path
  again.
- Each entry is opened with `openat(dirfd, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK |
  O_CLOEXEC)` (on Linux, `openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS` where present).
  `fstat` on the opened descriptor decides: a directory is walked from its own descriptor; a
  regular file is copied; anything else (a symbolic link, device, socket, pipe) is not copied
  and is listed as left out.
- A regular file is copied **from the descriptor that was checked**, hashed while it is copied,
  and stopped at the size cap during the copy, not after. `fstat` again after the copy: if the
  size, modification time or change time differ, the file changed during the copy; it is copied
  once more, and if it changes again the import stops and names it.
- The copy goes into a new revision folder (created exclusively) and is flushed to disk. Only
  the owner can enter or change these folders (0700; files 0400). The inbox never edits a
  finished revision. (This said 0500 first: then deleting the inbox's folder left the copied
  files behind.) An entry can be replaced by whoever can change the folders, so the bytes that
  are used are checked against the approved manifest each time, following no link; if they
  differ, nothing is given out and the share ends. Deleting is no secure erasure.
  The manifest digest is computed over the copy, not the source.
- Limits, checked before the yes is offered: text files only (UTF-8, no binaries), at most 500
  files and 20 MB per link (numbers to settle with the first pairs).

**Consent binds the staged manifest.** The link screen shows what the staged copy holds, and
the owner's `y` names its manifest digest; a `y` given to an earlier digest is refused. A change
to the source after staging does not touch the copy; `links` later shows it as a changed folder.
**The copy is what must not change**, from staging through release. The inbox verifies the
exact bytes it uses against the manifest's SHA-256, and the manifest against the digest the yes
named, at four points: at the yes, when a question is admitted, at each `consult` (layer 2) and
at release (layer 4). On a mismatch at any of them, nothing is admitted, sent to a model or
released, the revision is quarantined and the owner is told.

**Updating a link** is explicit, never automatic. `links` says when the chosen folder no longer
matches the snapshot ("3 files changed, 1 added since you made this link"). `update <link>`
stages a new revision the same way, shows the owner what it adds, changes and removes (names
and sizes, and the full list on request), and asks a yes like the first one; with no yes, the
old version stays. The link then has version 2: answers cite "as of version 2, 2026-12-28",
waiting replies that cite a changed or removed file are written again as a new revision, and
the old copy is removed by the rule below. The guest is told only that there is a new version:
"sam updated what this link opens (version 2, 2026-12-28)", never the list. A link that sends
without asking keeps sending only after the owner's yes to the new version, since that yes is
what covers the new files. The snapshot also makes layer 2 simpler (the box reads one folder
the program made, never the owner's own folders) and provenance exact (a citation names a file
of a known version).

**Snapshot states** (one revision):

| State | Next |
|---|---|
| staging | staged (copy complete, digest computed); discarded (the import stopped) |
| staged | admitted (the owner's `y` names this digest); discarded (`n`, or no answer within 7 days) |
| admitted | superseded (an `update` admits a newer revision); ended (the share ends; a link that ends unconnected leaves it admitted); quarantined (the copy does not match its manifest) |
| superseded, ended, quarantined, discarded | removed, by the rule below |

**When a revision and what came from it are removed** (the note's proposal). A discarded
staging is removed at once. A quarantined revision is removed once the owner has been told. A change is looked for before
a new link is made, before an example is taken from the copy, and once more right before a message
with a link is shown; a change found there ends the share, no link or example is shown, and a new
link that was refused uses no invitation. The owner counts as told of a share's end only when the
whole text was written to their terminal, and only of the shares it named: another that ended
meanwhile is still told. A share ends when the screen with the yes said, however long the yes took.
A
superseded revision is removed when no waiting reply, no prepared, handed or unknown send (the
"sent" record, below) and no live grant cites it. A link that ends before anybody is connected by it
removes nothing: the copy stays for the share until the share ends. When the share ends (`stop`, expiry,
a changed copy, `revoke`, a changed device or key) its revisions,
search data, waiting drafts and any per-question scratch are removed at once; only the "sent"
record (the exact replies sent, 30 days) and the refusal counts remain. Removal is deletion of
the files; the note claims nothing about the storage medium after that.

**Tests before the snapshot code merges:**
- a symbolic link as the chosen folder, as an entry, and swapped in for a file or a folder
  during the walk (a race harness): nothing outside the folder is copied;
- a pipe, a socket and a device in the folder: none is read (no hang), each listed as left out;
- a file grown, shrunk or rewritten during its copy: copied again or the import stops; no
  manifest mixes two versions of a file;
- a file over the cap, a binary file, too many files: refused before the yes, the cap enforced
  during the copy;
- the staged copy altered between staging and the yes, after admission, between a `consult`
  and release, and its manifest replaced with one of another digest: nothing admitted, sent to
  a model or released, the revision quarantined, the owner told;
- the source folder changed after the yes: the copy and every reply unchanged, `links` shows a
  changed folder;
- a `y` for an earlier digest (a stale screen): refused;
- after `unlink`, expiry and a superseding update: no file of the old revision remains except
  what a waiting reply or an unknown send still cites.

**The link's form: a line of text, not a web address.** There is no web page for a link. A
door 1 link is pasted only at `connect` in the requester's inbox window (design-ux's
`AIP1-LINK-…`). The proposal: `AIP1-LINK-` followed by base64url, without padding, of a UTF-8
JSON object with exactly these members:
- `v`: 1;
- `relay`: the relay origin;
- `owner`: the owner's user ID;
- `device` and `key`: the owner inbox's device ID and its **full** Ed25519 identity key (32
  bytes, unpadded base64 as the relay publishes it), never a fingerprint or a prefix of it. The
  device's Curve25519 key is taken only from the relay's device-key answer, and only when that
  answer is signed by this Ed25519 key;
- `master`: the **full** public key of the owner account's own identity (its cross-signing master key), in the
  same form. A contact's pin has four values: account, device, device key and this one. All four come from the
  link, so that none of them is the relay's word (review-security, 2026-12-26, before the form was released: a
  link without it is refused, and nothing asks the relay for it instead);
- `link`: the link ID (128 random bits);
- `secret`: the link secret (256 random bits);
- `invite`: the relay invitation (below), or the empty text in a link for a contact who is already connected;
- `until`: the last moment to connect.

**Parsing refuses**, with one line and nothing used ("This is not a link this inbox can use."):
a wrong prefix; base64url that is invalid or not canonical; more than 1 KB decoded; invalid
JSON; a duplicated, missing or unknown member; a value of the wrong form; and a relay origin
that is malformed, not HTTPS or ambiguous. An acceptable origin is:
- `https://` and a lowercase DNS host name (international names as A-labels), with a port only
  when it is not 443; no IP address, user part, path, query, fragment or trailing dot;
- with the owner's user ID on that same server: its server name equals the origin's host (and
  port). *To verify before building* against the pilot relay's server name; a relay whose user
  IDs name a different host is refused until this rule is revisited;
- in isolated development only (the inbox's development setting), also
  `http://127.0.0.1:<port>`: the number, as the program's own rule for a relay has it. The name
  `localhost`, and any name below it, is refused with either scheme.

**What is pinned.** The requester's consent screen names the canonical relay origin (in the
form above) and the owner's account, and says "linked, not verified". It shows no digits of the
key (review-security, 12-20: a few digits look like a check and prove nothing). Her inbox pins
the origin and the four values of a contact's pin from the link, and uses nothing else: that account, its device,
the device's full key and the account's full master key, each compared byte for byte with the relay's answer. Her inbox talks only
to that origin: it follows no redirect, uses no `.well-known` discovery and no proxy, as the
transport does today. It goes on only if the relay's answer for the owner's account has
exactly the pinned master key and exactly one device, the pinned one, with the pinned key and signed by that identity. Nothing in the flow forwards the link or its invitation to another
origin. "Linked" means only that the key came inside the link Sam sent; comparing a code
(Decision 011) is the separate, independent step that makes the contact "verified".

**The link is never retained or echoed.** The paste is read at a prompt that does not show it.
Only the parsed fields are kept, in the encrypted store. On the requester's side the invitation
is deleted once the account is `made` or `refused` (below), and the secret once the connection is
`connected` or refused, or the attempt expires or is abandoned. The pasted text, the secret and
the invitation never appear in logs, error messages, crash reports or diagnostics, on either
side. On the owner's side the assembled link appears only on the screen where it is made; the
inbox keeps the secret in the encrypted store while the link is live or used, and **deletes it
when the link ends** (`unlink`, `until` passed unused, the grant's expiry). After that the
link's envelopes cannot be authenticated, and get no answer (below).

**Where the guest's relay account comes from** (the lead's decision, 12-20: option a). The
link carries a **one-use relay invitation** on the sharer's relay (Decision 009's invitation
token). Ana's setup uses it to make her account there, and asks only a name and a passphrase:
the relay password is generated and kept in her store (Decision 015's one secret, which v0.2.0
builds). Consequences, said plainly on the link screen and in the guide:
- **The link is a secret.** It is shared privately; it works once and expires. A link not
  connected by its `until` (default 7 days, never later than its invitation's own end) is dead
  to the owner's inbox, and the owner makes a new one; once connected, the grant lasts as the
  owner set it (default 30 days). The invitation inside it lives on at the relay until its own
  end (below, "Least authority").
- **Each guest is an account on the sharer's relay.** That fits the project's pilot relay
  first, a person's own relay (Decision 008), and an organisation's relay later.

**Who may make guests: a narrow minting right, never admin power** (the lead, 12-20: a
developer we invite must not need a server first). On a relay whose operator allows it (the
pilot relay first), the operator gives each sharer **a batch of guest invitations**: for
example 10, each single-use, each with its own expiry (default 30 days), made with the relay's
existing invitation mechanism (Decision 009) and handed to the sharer once, as a block the
sharer pastes into their inbox (`guests add`), where it is kept in the encrypted store. Each
link uses one invitation from the batch; the inbox shows "8 guest invitations left, until
2027-01-19". That is the whole right:
- **quota** = the batch size; more needs the operator again;
- **expiry** = each invitation's own, enforced by the relay;
- **revocation** = the operator deletes the sharer's unused invitations at the relay (and any
  guest account, as for any account), with no change on the sharer's side;
- **no other power:** the sharer's inbox never holds a relay-admin credential; an invitation
  can only make one account. A person on their own relay mints a batch for themselves the same
  way, so there is one mechanism and no admin credential in any inbox.

**To verify before building**, on the relay the pilot uses (the test relay is Tuwunel 2.1.0
today, Decision 001) and on the own-relay path of Decision 008, from the server's own code or
documentation and a local probe: that an invitation is single-use; that it carries an expiry the
relay enforces; that the operator can delete an unused one; how long a pre-minted invitation
really lives; whether a client can check one without using it; and how the relay answers a
used, expired or deleted one. These materials do not establish any of it for those relays. If
one does not hold, the minting right is redesigned before code. **For review-security, with
layer 2:** the batch block is a secret like the link; what a stolen batch allows (up to N
accounts on that relay, no access to the sharer's inbox or links); and that a guest account is
only ever an account, with no right on the relay beyond any other.
- **It narrows strangers** (below): on a relay that does not federate, only accounts made by an
  invitation can reach the owner at all, and the owner's own links made most of them.

**First contact: one authenticated connect envelope.** Once her account exists, the
requester's inbox sends one connect envelope, Olm-encrypted from its own device to the owner's
pinned device as a to-device message, so that the owner's inbox can read it without joining or
making any room. It carries the relay origin; the owner's user ID, device, device key and master key; the link
ID; the requester's user ID, device ID, device key and master key; a connect ID (128 random bits, fixed
for this attempt); and `mac`. The secret itself is never sent.

**Every MAC in this flow has one canonical, versioned input.** It is HMAC-SHA256, keyed with
the link secret, over this encoding (the note's proposal):
- a label naming the message, one of `aip1/link/connect`, `aip1/link/accept`,
  `aip1/link/refuse` and `aip1/link/room`;
- the version, one byte, `0x01`;
- twelve fields in this fixed order: relay origin (its canonical form), owner user ID, owner
  device ID, owner device key, owner master key, link ID, requester user ID, requester device ID,
  requester device key, requester master key, connect ID, room ID; then the two of amendment 1,
  the digits and the question's SHA-256: fourteen in all.

In all four messages the owner's values are the saved link's, and the requester's those of the
attempt, which never change.

The label and each field are written as their length (4 bytes, big-endian) followed by their
UTF-8 bytes. Keys are in unpadded base64 as the relay publishes them; IDs are exactly as
carried. The room ID is empty (length 0) on every message that is not about a room; on
`aip1/link/room` it is the pairing room's ID, so a MAC for one room cannot announce another.
MACs are compared in constant time. The owner's accept, its refusal and its room announcement
are sent the same way, Olm-encrypted from the owner's pinned device to the requester's device,
each with its own label; the requester's inbox acts on none that fails these checks.

**Authentication first, then the link's state.** The owner's inbox handles an envelope in two
separate steps.
1. **Authenticate.** All of these must hold: the Olm message decrypts; its sender device and
   key are the requester device and key the envelope names; the relay and the owner's four values
   are its own; the link ID names a link whose secret it still holds (live or used); the
   envelope is in the encoding above, with version 1, and the MAC verifies; and the requester's
   device belongs to the named requester account on the relay's current answer, as its only device, signed by the
   identity whose master key the envelope names. Until the digits match, this only reads: Sam's inbox signs nothing
   of the other account and uploads nothing. **If any of
   these fails, the inbox stays silent:** nothing is sent back, no key is shared, no room is
   joined or made, and nothing durable is kept beyond the daily count of failed attempts. An
   ended link has no secret (above), so its envelopes always end here.
2. **Decide on the link's state**, under the link's lock, for an authenticated envelope only:
   - live and before its `until`: accept (below);
   - used by exactly this tuple (requester user ID, device, key and connect ID): resume
     (below), never a second accept;
   - used by another tuple (another key, another device of the same account, or another
     connect ID): one fixed refusal ("this link no longer works"), counted, and the owner's
     `links` says "someone tried a used link". Once the room is ready nobody new is looked at
     for this link (below), so a stranger may get no answer at all;
   - past its `until` or its grant's end, before its secret is removed: treated as ended, so
     silent, as in step 1.

**An unrelated invitation or envelope is inert.** Envelopes from accounts the inbox has not
paired with are looked at only while at least one link before its `until` is live or
connecting, at most 10 per
sender and 100 overall per hour (the note's proposal; the rest are dropped unread), with no
notice to the owner beyond a daily count. The relay's account creation cost (Decision 009)
stays the real limit on volume.

**Accepting is one atomic step.** In one store transaction the owner's inbox marks the link
used, records the accepted tuple, creates the contact pinned to that key in the state
`connecting`, and records one **room-setup operation** for it, whose ID is derived from the
link ID and the connect ID. Only after the commit does it send the acknowledgment and start the
operation.

**Room setup is one durable operation, resumed, never repeated.** Its steps, each recorded in
the store as it completes:
1. **create**, in three recorded states:
   - **not sent:** the create request has never been submitted. Before submitting it, the
     inbox writes and flushes **create in flight** (with the operation ID), then submits the
     pairing room's creation, as paired rooms are made today, with both pinned devices and the
     operation ID in its creation content.
   - **create in flight:** a request may have reached the relay. On a clear answer the room ID
     is recorded (**created**). On an ambiguous one (a timeout, a lost response, a crash), the
     inbox **never issues a second create**: a lookup that finds no room proves nothing, since
     the first create may still commit. It reconciles positively only: it keeps looking among
     its joined rooms for one whose creation content carries the operation ID, at growing
     intervals for up to 24 hours. Found: **created**, with that room. Not found by then: the
     operation stays **unknown**, connecting stops with "this link could not be connected;
     Sam can make a new one", and the link is ended (its secret deleted). A room that appears
     later with that operation ID is left and forgotten. No refusal is taken as
     proof that nothing was made, HTTP 429 included: only an answer that names the room ends
     the search. If the relay offers an idempotent
     create (to verify), it replaces this: the same request is re-sent with the same key.
   - **created:** the room ID is recorded; the next steps follow.
2. **invite:** the requester's account is invited to that room, and to no other.
3. **announce:** the room ID is sent to the requester's device in an `aip1/link/room` message,
   whose MAC binds the room ID.
4. **ready:** the requester's pinned device has joined the room, and the owner's inbox has that
   device's key for it.

After a crash or a restart, the inbox resumes the operation at its recorded step. The same
authenticated envelope arriving again does the same: it re-sends the acknowledgment and resumes
the operation where it stands (announcing again a room already made), so a retry never makes a
second contact or a second room. Step 1 never makes a second room, so two rooms with one
operation ID cannot come from this inbox; one found anyway is left and forgotten. *To verify before building* on the
pilot relay: that the creation content is kept and readable, and that a room whose creation
response was lost appears in the joined-room list.

**What the words mean.** The **acknowledgment** is the owner's `aip1/link/accept` message: the
link is used by this tuple and the contact exists on Sam's side. It does not mean that a room
is usable. **Connected** means the room is usable: on the owner's side, step 4 is done; on the
requester's side, her inbox has verified the room announcement, joined that room and seen the
owner's pinned device in it. Until then both sides show "connecting", and no question is asked
or answered: the requester's agent cannot ask through the link, and Sam's inbox admits no
question from that contact. **One exception in the first 0.3** (amendment 1, "Waiting questions
are kept"): the one question that came in the authenticated envelope and was committed at the
match. Sam can decide about it before step 4, and the decision is only saved in Sam's inbox:
nothing is encrypted, sent or signalled for it before step 4 is done.

**The limit**, said on the screen already ("Send it only to ana"): single use means **first
valid connection wins**, not "only Ana": whoever gets the link first is the contact, which Ana
will notice when her own connection is refused. Verification (comparing a code, Decision 011)
turns "linked" into "verified".

**Without roomless delivery, links fail closed.** *To verify before building*, on the pilot
relay and on the own-relay path: that the relay answers device-key and one-time-key queries for
an account that shares no room with the asker, and delivers a to-device message between two
such accounts (the transport already sends to-device messages, Decision 001). Where it does not,
the inbox makes no link on that relay: the link screen says "this relay cannot carry links
yet", and nothing else is tried. **A provisional join is not shipped by this decision.** The
fallback once considered (a bounded join of a room the requester makes, read without sending
anything in it) ships only if two claims are first demonstrated on a real relay and separately
reviewed: that the owner's inbox can decrypt the envelope there without sending anything (no
key request, receipt, typing or presence), and that a failed or hostile room leaves no side
effect. Its MAC would then carry that room's ID, in the encoding above.

**Connect states:**

| Side | State | Next |
|---|---|---|
| owner, per link | live (secret held) | used (one atomic accept of one tuple); ended (`unlink`, `until` passed) |
| owner, per link | used (secret and tuple held) | ended (`unlink`, grant expiry); an authenticated repeat from the same tuple resumes, one from another tuple is refused |
| owner, per link | ended | the secret deleted; every envelope gets silence |
| owner, per share | connecting (room setup at create, invite, announce or ready) | connected (ready done); ended (with the link) |
| owner, per share | connected | ended (with the link) |
| requester, per attempt | envelope sent | acknowledged (a verified accept); refused (a verified refusal); expired (`until` passed with no answer) |
| requester, per attempt | acknowledged | connected (a verified announcement, both seen in the room, the owner's device and keys seen); ended (24 hours after the first verified answer, a room that fails its checks, changed keys, or `stop`) |
| requester, per attempt | connected | ended (`stop`, changed keys, the contact ended) |

Until it is connected, refused or expired, the requester's inbox re-sends the same envelope at
growing intervals (the note's proposal: from 1 minute, doubling, at most hourly), and sends
nothing else. Every repeat is the envelope as it was first made, its question included. The
re-sending stops at `until`, also after an acknowledgment, because the owner's inbox answers nothing
about a link from then on; at the question's own end, because the question is deleted then; and at
the end of the requester's own time (next paragraph). Whichever is first counts.

**The requester's own time.** From the first verified accept or announcement on, the requester's
inbox has 24 hours to finish, written once with that answer. They run also past the link's `until`.
Within them it joins, signs and connects; the time is read again just before each. Once they have
passed, the attempt has ended for good: nothing is joined, signed or shown as connected any more, the
person is told, and a new link is needed. (The requester's inbox does not know when the share ends, so
that is no limit here. The owner's inbox may show the person as connected; its owner can end that.
After a stop of a connected share it can see that the owner's account left: amendment 1, "Stop after
they were connected". After a share's own end it still sees nothing.)

**The question's own time.** The requester's inbox keeps its question until its answer was shown, its
own end, or the end of the attempt, whichever is first, connected or not. It is deleted at its end
also when the inbox is opened later without its relay.

**One name for one project.** With one owner no two projects have the same name here, those that are
only waited for included. It is asked for before the yes and checked again when the attempt is saved.

**The requester's own end.** `stop` ends an attempt or a connection in the requester's inbox alone.
Nothing is sent and the room is not left, so the screen says that no message goes to the owner. The
attempt's secret, digits and question are deleted with it.

**No signature before the room.** Sending the request takes on nothing about the owner. The owner's
identity is signed only when the requester's inbox has found in one reading of the room's state that
both it and the owner have joined, that the owner made the room, encryption, and nobody else. A
reading that does not show both proves nothing, and is made again. A room that fails is its own
reason, not a changed device. If the account, device or keys are not the pinned ones, and were those
of a contact, everything with that contact ends, in both directions.

**Tests before the connect code merges:**
- **a create that commits late:** the create's response is lost, a joined-room read right after
  finds nothing, then the room appears: no second create is ever sent, the room is found and
  used; and the same with the room never appearing: no second create, unknown after 24 hours,
  the link ended, the late room left;
- **competing claims:** two valid envelopes for one live link, from two keys, delivered at once
  and across an owner restart: exactly one tuple accepted, one contact, the other refused;
- **a lost acknowledgment:** the acknowledgment dropped, then the same envelope again, before and
  after an owner restart: the same acknowledgment, no second contact;
- **an interruption after accept:** the owner's inbox stopped after the commit and before the
  acknowledgment; after the room was made and before its ID was recorded (the creation
  response lost); after create and before invite; after invite and before announce; and the
  requester stopped after the acknowledgment. On restart, and on the same envelope again:
  exactly one contact and one room, the operation finishes, and neither side shows connected
  before ready;
- before connected: a question from the requester and a reply from the owner are both refused, but
  for a decision about the committed first question, which is saved locally and leaves nothing on
  the wire (amendment 1);
- a room announcement with a wrong MAC, another room's ID, or from a device other than the
  pinned one: no room joined;
- an already-used link from another key, another device of the same account, and a new connect
  ID: the one fixed refusal, counted, nothing else changes;
- authentication failures: a forged or altered field (relay, owner, device, requester key, link
  ID, connect ID), a wrong MAC, a MAC over another label or version, a non-canonical encoding
  (fields reordered, a length altered, the boundary between two fields moved), an Olm sender
  that does not match the envelope, a device not on the requester's account: no answer of any
  kind, no room, no key shared;
- an ended or expired link, with a MAC that was correct: silence, before and after the secret
  is removed; after the end, the secret is gone from the store;
- floods from one sender and from many: the limits hold, and a valid envelope re-sent later is
  still accepted before its `until`;
- a relay without roomless delivery: no link made, and the screen says so;
- link parsing: each refused form above, including duplicated members, non-canonical base64url,
  `http://` outside development, an IP host, `:443` written out, a user part, a path, and a
  `key` that is a fingerprint or shortened;
- a relay answering with a redirect to another origin during registration or connect: not
  followed, nothing sent there;
- after success and after each failure: the link, its secret and its invitation are absent from
  logs, errors and crash reports; from the requester's store once connected or refused; and the
  secret from the owner's store once the link ends.

**Trust levels:** *linked* (the key came with the link, over a channel the owner chose) is
enough for "each reply waits for you". *Sent without asking* needs *verified*, shows the list
again and takes its own yes (golden path, the `--without-asking` step). A contact's trust level
comes from the owner's own link record, set when Sam made the link (a door 1 link or a
connector link, door 2), never from anything in an envelope; *connector* is the door 2 level
("Door 2", below).

**Free-form questions replace request types on this path.** A question is text, at most 2,000
characters, counted against the link's quota before anything else runs. The requester's inbox
keeps each question it sent only if Ana chose `asked` when she connected (off by default); the owner's `links` keeps the
questions and replies per link, in the encrypted store. This is a wire change (a new request
type, `link.question`), so the spec gains a section, and v0.1 peers refuse it as an unknown
type, as today.

### Layer 2. The closed box (operating system)

**What the box is for.** The answerer's input is text chosen by the other side, and its
behaviour follows a model's output. Instructions cannot hold it. The box makes the operating
system hold these, whatever the answerer does:

- (a) it reads the link's admitted snapshot and its own fixed program, and nothing else;
- (b) it has no network at all, and no way to reach another process or service on the computer;
- (c) it starts no program and no thread it was not built with, and gains no privilege;
- (d) it keeps nothing: one process per question, private scratch space deleted with it, no
  remnant visible to the next question.

**What the box does not cover, said once.** It protects the owner from the answerer. It does
not protect the owner from another process running with the owner's own account rights (the
owner's everyday agent with a shell, malware): that process can read the snapshot, the
original folders and the inbox's files directly, and could interfere with the box's
enforcement. A phone holding a decision key, later, can protect the signature on a decision;
it does not by itself protect the computer's files or this enforcement from a compromised
owner account.

**The shape: the inbox owns everything that leaves; the answerer only chooses passages.** The
owner's inbox (outside the box) keeps the store and its keys, the relay session, the model
provider's credential, the provider route and settings, the quota and the per-question state.
The answerer gets **one inherited socketpair** to the inbox and nothing else. Over it, it may
send only these typed requests, each checked by the inbox:

- `list` — the admitted revision's manifest (paths and sizes; the inbox answers from its own
  record);
- `read <path> <first line> <last line>` — a bounded range of one file of the admitted
  revision;
- `search <words>` — the inbox searches the admitted revision itself and returns matching
  ranges;
- `consult <ranges>` — ask the model about these ranges;
- `answer <sentences with citations>` — the result, handed to layer 4.

**For `consult`, the inbox builds the provider request itself:** fixed instructions, the
question (marked as the other side's words), and the bytes of the named ranges, which it reads
from the admitted revision (never text the answerer supplies). It sends that request to the
one configured provider route, with no provider-side tools or memory. It returns the model's
text to the answerer as data. The answerer never submits a prompt, a URL, a tool call or a
route, and anything else on the socketpair ends the question.

The inbox checks before every transmission:
- the link is still live and the grant unchanged;
- the revision is still the admitted one;
- the question's limits are not spent: calls (default 4), bytes sent (default 64 KB), message
  size, and the question's total time.

Once a check fails, nothing more is sent for that question. Release authority stays in the
inbox: an `answer` is only a candidate for layer 4 and the owner's decision.

**The send boundary, exactly.** For each `consult`, the inbox reads the named ranges once from
the admitted revision's immutable copy, verifies those bytes against the manifest's SHA-256,
and sends exactly those verified bytes; it never resolves a path again after validation.
Revocation, `stop`, a link's end and a provider submission are ordered at the inbox under one
lock: a revocation that wins prevents the call; a submission that wins is sent, and a request
already sent cannot be recalled (the link screen and `unlink` say so). This race is part of the
native and broker evidence below.

**What reaches the model provider, said where the owner consents** (the link screen and the
first-run screen): the provider's name and address; that the question and the passages the
answerer selects are sent there; that this happens even when the reply then waits, is refused
or is never sent; and that the passages sent need not be the ones a reply cites. The provider's
own retention is the provider's terms: running the answerer locally makes no promise about it.
A local model, later, takes the same route through the inbox.

**What influence the answerer keeps.** It still chooses which approved passages are sent and
when, within the question's budget; that choice can depend on what it read. The defence is the
restriction of the data (only the admitted snapshot, which the owner agreed may reach that
provider), of the destination (the one fixed route) and of the budget (calls, bytes, time); it
cannot add text of its own to anything that leaves.

**The snapshot is bound to what the owner saw.**
- **At import, before the yes is offered**, the inbox copies with no-follow opens (layer 1 says
  how). It rejects anything that is not a regular file (links, devices, sockets, pipes) and any
  path that leaves the chosen folder. It caps bytes during the copy, not after.
- **The yes binds the copy.** It names the digest of the copied manifest (each file's path,
  size and SHA-256), and the screen shows what that copy holds.
- **The copy is what must not change, through release.** A change to the source after the copy
  does not reach the copy (layer 1); a change to the copy stops everything that uses it. The
  exact bytes and the manifest digest are verified at the yes, at each question's admission, at
  each `consult` (the send boundary, below) and at release (layer 4). If the staged copy does
  not match at the yes, the owner reviews again; after the yes, a mismatch quarantines the
  revision, nothing more is sent or released from it, and the owner is told.
- **The answerer never opens the live folder.**

**Linux: the full profile, or no automatic answering.**

- **The profile:**
  - bubblewrap with every namespace unshared, an empty network namespace,
    `--disable-userns`, `--die-with-parent`, `--new-session`, `--clearenv`, all capabilities
    dropped;
  - read-only binds of the fixed program and the admitted revision only;
  - a private, size-limited tmpfs;
  - no `/home`, no host sockets or services, no `/proc` unless proven needed.
- **The answerer's own filter, after start, before it reads anything:**
  - no_new_privs, and Landlock where present;
  - an audited **default-deny** seccomp policy written for the actual worker's needs, not a
    short deny list. Process and thread creation, access to other processes, IPC beyond the
    one socketpair, network and asynchronous I/O are all denied by default.
  - The architecture is checked.
- **The inbox's side:**
  - It passes exactly stdin, stdout and stderr (to /dev/null or its own pipes) and the
    socketpair, with every other descriptor closed. Each is proven by test, not assumed.
  - It sets the resource limits (CPU time, memory, file size, open files) and kills the process
    on the wall-clock limit.
  - It removes the scratch space and confirms teardown.
- **Readiness comes first.** The answerer reports ready only after its filter is installed.
  No question, manifest, credential or provider call reaches it before that. A missing or
  malformed readiness, a crash or a timeout ends the question with nothing sent.
- **Where the full profile cannot run or be verified** (stock Ubuntu 24.04 and later, whose
  AppArmor policy restricts unprivileged user namespaces; a missing bubblewrap; a kernel
  without what the filter needs), **automatic answering is refused**. The link screen says so in
  one line before any link is made. The note does not recommend changing the host's security
  policy to enable it. Manual handling stays available, because it needs no box: the owner
  picks the cited lines and approves the reply, and no model is involved (the link screen:
  "no reply is written for you; each question waits and you choose the lines"). The guide names the
  systems where the full profile is supported, as the native tests below establish them.
- **Install:** the `bubblewrap` package, named in the guide and in the refusal line.

**macOS: a conditional path, not cleared for release by this note.**

- **The candidate:** Seatbelt, applied in process with `sandbox_init` right after start and
  before readiness:
  - deny by default;
  - read only the admitted revision's folder, the program's own file and the system library
    cache;
  - write only the private scratch folder;
  - no exec or fork, no network, no Mach service lookups (the answerer does no TLS: the inbox
    makes the provider call outside).
  Applying it in process means the socketpair is open before the policy starts, and exec can be
  denied entirely.
- **Status.** Apple marks `sandbox-exec` and `<sandbox.h>` deprecated and calls the profile
  language "not considered API". Chromium, Bazel, OpenAI Codex and Anthropic's sandbox-runtime
  rely on it today.
- **Only validated combinations.** Automatic answering runs only on macOS versions and builds
  validated with the production launcher and the actual signed, shipped program. It fails
  closed on any other version, and whenever the policy's application or support is uncertain.
  Manual handling stays available.
- **No replacement is named.** Endpoint Security's descendants client (macOS 27) is a direction
  to evaluate later, not a proven replacement, until equivalent controls are validated.

**The per-question probes are regression signals, not proof.**
- **Before readiness, the answerer must fail to:**
  - read a canary outside the snapshot;
  - connect to loopback or to a public address;
  - create a socket;
  - start a program;
  - write outside its scratch space.
- **Positive controls make a denial mean something.** Each probe has one that succeeds under
  the same conditions: the canary exists and is readable outside the box, a listener exists, and
  the program to start exists. A denial then cannot look like success merely because something
  was missing.
- **If any probe succeeds, or a control fails,** the inbox refuses the question, stops automatic
  answering on every link, and tells the owner.
- **The probes do not establish the policy,** and they do not guarantee that an OS change is
  detected. The native proof below does that.

**Native proof before merge, on each supported system** (Linux: the distributions named in the
guide; macOS: each validated version). Synthetic data, the exact release launcher and the
shipped program:
- **Positive:** a range read of the snapshot and the socketpair exchange work.
- **Negative:**
  - access outside the snapshot;
  - local and external network;
  - host IPC and services;
  - process and thread creation;
  - leaked descriptors and environment;
  - remnants from one question in the next.
- **Resources:** exhaustion of each resource limit, and teardown after it.
- **The request boundary, each with zero unauthorized data sent:**
  - a wrong link or revision;
  - a snapshot mutated after admission;
  - malformed and oversized requests;
  - an attempt to send an arbitrary model payload;
  - a provider redirect or a tool instruction in the provider's reply;
  - revocation racing a provider submission (a revocation that wins sends nothing);
  - start-up failure and timeout.
- **Failure paths:** a missing policy, malformed readiness, a crash, an unsupported OS, and
  cleanup after each.

**Before sending without asking is enabled** (separately reviewed): the encrypted local "sent"
record, with its states, its order of recording and sending, and its failure rule ("The inbox
with no window open", below).

### Layer 3. Intelligence

The model gets what the inbox builds for a `consult` (layer 2): fixed instructions (answer
only from these passages; cite every sentence; say when they do not answer; refuse what is not
about them), the question as the other side's words, and the passages. No provider-side tools
or memory, and no memory across questions or contacts: a follow-up is a new question. It may narrow: refuse,
or mark a reply for the owner ("this looks private") which turns a without-asking link's reply
into one that waits. Nothing it outputs can send, widen a link, or choose a mode. The provider
and its key are the owner's choice, configured in the inbox. The first-run screen and the link
screen say that the question and the selected passages go to that provider, whether or not a
reply cites them and whether or not a reply is sent. Any model-assisted draft, including one
that waits for the owner, needs the supported, verified box (layer 2). Where the box is
refused, only manual handling exists: the owner picks the lines and approves, with no model.

### Layer 4. Output check (code)

The answer comes back as sentences, each with a citation: a manifest entry (by its number in
the admitted manifest, not a path the model writes) and a first and last line. Code checks each
one: the entry is in the admitted revision, the lines exist, and the cited bytes, read from the
admitted revision, match the manifest's SHA-256. That validated span is what the rest is made
from, never the model's own fields:
- **for a link that sends without asking** (and door 2's public subset), the text sent is taken
  from the span's bytes in the snapshot: the cited lines, or the exact part of them the sentence
  quotes, located by the inbox. A sentence that is not, after whitespace normalisation, a quote
  of its cited lines is removed, so no paraphrase leaves unreviewed;
- **for a link that waits**, paraphrase is allowed and the owner sees the cited span beside each
  sentence;
- **provenance** (path, lines, version and date) is written by the inbox from the manifest,
  never copied from the model's output.

A sentence that fails is removed, and a reply with no sentence left becomes "the files I can
read do not answer this". Size limits as today; the release gate (G1 to G12) re-checks scope
and mode.

**Rechecked at release.** Just before a reply leaves, sent without asking or approved, under
the link's lock: the exact revision is still the admitted one, and its manifest still has the
digest the yes named; every cited span is read again from the admitted copy and its file's
bytes match the manifest's SHA-256; the grant and mode are unchanged; the recipient is the
contact the question came from on that link; the question was within the day's quota; and
neither the link nor the question has expired. If any fails, nothing is sent and the owner sees
it refused for "the link's limit" (a copy that no longer matches is also quarantined, layer 1).

**Provenance per sentence** (design-ux's question 7): the file's path inside the link, the
line range, and the snapshot's date ("from api/refunds.md, lines 12-13, as of 2026-12-20").
That is what review shows the owner, and what the requester's agent receives with each
sentence. It tells the requester the names of the files quoted (never the list of what the
link opens), and the link screen says so ("ana will see the names of the files quoted").

**A reply with nothing left** is `no-answer` on the requester's side (in place of today's
`no-facts` for link questions): an allowed reply that found nothing answering this question in
what was opened, which says nothing about anything else.

## Rules that cross the layers

- **A reply goes only through the link and copy it was written for.** A reply whose link was
  ended, or whose approved copy was replaced by an update, cannot be sent; the inbox checks
  both at the moment of sending (layer 4, "Rechecked at release"), and the owner sees it as
  refused for "the link's limit".
- **A link that reached an agent or any unintended place is exposed.** It is not used: the
  sender ends it (`unlink`) and makes another. The screens say so in the owner's words
  (design-ux).
- **The other side's text is inert on screen.** Everything not written by the program (the
  other side's words, contact labels, file names from a snapshot, a model's text) is shown as
  plain terminal text with control characters and escape sequences visibly escaped, on both
  sides, in every list and screen.
- **Secrets and content stay out of diagnostics.** No link, link secret, invitation, enrolment
  code, token, question, reply or file text is written to a log, an error message, a crash
  report or telemetry, on either side or at the relay.
- **The experience's words** are design-ux's pages (signed off by review-security for the
  experience only); the code takes its words from them.

## The inbox with no window open

The lead's decision (12-20): inside 0.3. Answering while the owner is away is the point.

- **What runs.** A background inbox, installed by an explicit owner command (`background on`
  in the inbox; a launchd agent on macOS, a systemd user service on Linux), runs layers 1 to 4
  and the relay. It needs the store open: **the owner unlocks it once, in the inbox window,
  after each login**, and the background inbox keeps the key in memory only. Every start
  begins with sending without asking off until the owner turns it on there (the "sent"
  record, below). After a reboot,
  answers stop until the owner opens the inbox once; the window says so. (Keeping the
  passphrase in the OS keychain is set aside for now: on Linux any process of the same user can
  ask the Secret Service for it, which would hand the store to the everyday agent.)
- **What "while you're away" means, on the screen:** links that send without asking answer
  (verified contacts only); on door 2, only answers that quote nothing but the files the owner
  marked shareable without asking are sent, from that public subset alone ("Mode on door 2");
  every other reply waits, and the requester's agent is told "waiting for the owner's approval;
  this can take hours". And the computer must be on and logged in.
- **Where decisions happen.** Only in the owner's inbox window: `agent-inbox` opened in a
  terminal connects to the background inbox over a UNIX socket in the inbox's folder (0700,
  peer user checked), and `review`, `links` and the link screens work there as today, with the
  same terminal checks for each `y` (the paste boundary of the lean session). The background
  inbox has no other way to take a decision.
- **What the everyday agent gets** (MCP, Decision 003's bridge): prepare a link (a pending
  proposal the inbox shows from its own record, never the agent's description), a count of
  replies waiting, and, on the requester's side, ask through a connected link. No verb decides.
  The prepare call can only add a pending proposal: it cannot create, widen or confirm one, at
  most ten wait at a time, and the window shows each from the inbox's own record. **No tool takes
  a link to connect:** a link to connect is pasted only at the requester's own inbox prompt
  (`connect`), which does not show it. The waiting notice reaches the agent the only way MCP
  offers, in the result of the bridge's own tools, as one fixed sentence the bridge writes, with
  no count and no word of the other side ("something is waiting for your owner in their inbox
  window; you cannot see or decide it"), not repeated per arrival; an operating system
  notification, where there is one, says the same and opens nothing.
- **Close and stop are two commands.** `close` (and the terminal window's own close button)
  ends the window; the background inbox keeps running and answering. `stop` asks, then ends the
  background inbox. The inbox does not start by itself at login without the passphrase.
- **What is kept, and survives a stop or a restart**, all in the encrypted store, readable only
  in the owner's window, never handed to any model or to the bridge:
  - **Waiting replies.** The answerer writes the reply when the question arrives, before the
    owner looks; that text is kept as the revision the owner approves, digest-bound as today.
    If the link is refreshed and a cited file changed, the reply is written again and shown as
    a new revision. A waiting reply expires with its question (default 7 days).
  - **The "sent" record** (the lead, 12-20: the automatic path does not ship without it): for
    each reply sent without asking, the exact reply text (not the question), a send ID, its
    contact, link, revision and time, kept 30 days, its end date shown. Its states, below. The
    window opens with "since you last looked: N sent without asking, N waiting, N refused", and
    also counts the sends whose outcome is unknown (design-ux's words); the lists show
    identifiers, contacts, times and counts; a reply's text appears only when the owner asks for
    that one.
  - **Refusals and their reasons,** shown to the owner only (the asker's refusal never says
    why), as one of five fixed reasons: the link's limit (ended, question too long), over the
    day's number, the answerer declined (marked as its judgement), the output check failed (no
    sentence could be traced to the files), a problem on this computer (the box, the store, the
    provider).
  - **On the requester's side, `asked`:** off by default; Ana chooses it when she connects.
    When on, each question her own agent sent, its status and its answer, kept 30 days or until
    the contact is ended, in her window only.
- **"Nothing else changed" is computed, not assumed.** At each look the inbox keeps a digest
  of its contacts, links, permissions, trust levels and settings; at opening it compares, lists
  every difference with how it was made, and says "Nothing else changed in your contacts, links
  or permissions" only when the comparison finds none. Every such change can only be made in
  the window, so a change the owner did not make shows up as one. The statement is about the
  inbox's own record, within the same-user limit below.
- **The limit, said once:** the window's checks keep an agent's tools from deciding; a process
  with the owner's full shell rights can do what the owner can. A phone with its own decision
  key, later, protects the decision's signature, not the computer's files or enforcement.

**The "sent" record's states** (one reply sent without asking, on either door):

| State | Meaning | Next |
|---|---|---|
| prepared | the exact reply and its send ID (128 random bits) are written and flushed; not handed to transport | handed; withdrawn |
| handed | the mark "handed to transport" is written and flushed, just before the one send call | confirmed; unknown |
| confirmed | the relay's confirmation (below) for this send ID | final; deleted after 30 days |
| unknown | handed, with no confirmation (crash, lost response, timeout, or not found by reconciliation) | confirmed, by reconciliation; otherwise stays unknown, shown, until its 30 days end |
| withdrawn | proven never handed: a release check failed, or a restart found it `prepared` with no `handed` mark | final; deleted after 30 days |

- **Order.** Write `prepared` and flush it; recheck at release (layer 4); write `handed` and
  flush it; send, with a Matrix transaction ID derived from the send ID; write `confirmed`. The
  send call is made only after `handed` is on disk, so a record without that mark was never
  handed to transport. If `prepared` or `handed` cannot be written, nothing is sent.
- **The words.** **Confirmation** is the relay's success answer to the send call, naming the
  event it stored for that transaction ID; or, in reconciliation, the inbox's own event found in
  the room carrying the send ID. It means the relay accepted the event into the room, not that
  the other side received or read it. A **receipt** is the receiving inbox's own record that it
  has shown a send ID; it is never sent back (the inbox sends no read receipts), and no state
  here depends on it. A reply counts as sent, in the window and in every count, only once it is
  `confirmed`.
- **The receiving side shows a send ID once, within a bounded scope.** Its dedupe key is the
  sender's user ID, the sender's device ID, the link ID and the send ID: the same send ID from
  another sender or on another link is a different reply. Seen keys are kept 7 days (the note's
  proposal). The sender never sends a send ID again later than 24 hours after its `prepared`
  time, so a repeat cannot outlive the receiver's record of it.
- **After a crash or a lost confirmation, reconcile before any retry.** The inbox looks for its
  own event with that send ID in the room; found, the record is `confirmed`. If it is not found,
  the record is `unknown`, and it is sent once more, with the same send ID and transaction ID,
  only if all of these hold: sending without asking is on (below), the release recheck passes
  again (the link, the copy, the contact), and it is within the 24 hours. *To verify before
  building:* that the relay returns the same event for a repeated transaction ID, also after the
  inbox restarts, and that the inbox's own echo carries the transaction ID.
- **Only a reply proven never handed becomes `withdrawn`.** `unlink`, the link's expiry or an
  update that replaced the cited copy withdraws a `prepared` record and never replays any
  record. A record that was `handed` and not confirmed stays `unknown` through `unlink` and
  expiry: it is kept, with its exact text, for the record's 30 days, shown as "may have been
  sent", and reconciled while the room can still be read. **Unknown is never shown or counted as
  not sent.**
- **Sending without asking starts off, and stays off until its clean state is proven.** Every
  start of the background inbox (a login, a restart, a crash) begins with it off on every link,
  whatever was recorded before. It is turned on only in the window, at the unlock or later, when
  all of these hold: the **store health check** passes; every `handed` record has been
  reconciled to `confirmed` or `unknown`; and the owner says `y`. The owner looking is not
  enough by itself. **An audit-write failure** (any failed write or flush of this record) turns
  it off at once on every link, in memory; the inbox then tries to record the stop in the store,
  and since every start begins off, a stop it could not record still holds after a restart. The
  health check (the note's proposal): a probe record is written, flushed, read back and
  decrypted; the store's own integrity check passes; at least 64 MB are free on its volume. It
  runs at the unlock, when the owner opens the window, and on request.

**Tests before the automatic path merges:**
- a crash after `prepared` and before `handed`: the record becomes `withdrawn`, nothing was
  sent; a crash after `handed` and before the send call, after the send call and before
  `confirmed`, and a lost confirmation: the record is `unknown` or `confirmed`, never
  `withdrawn`; the receiver shows the reply at most once; nothing is counted as sent until
  confirmed;
- every screen and count, with records in each state: an `unknown` send is never shown or
  counted as unsent, nor as sent;
- a failed write or flush of the record (a full disk, a read-only store, an injected flush
  error): nothing sent, sending without asking off on every link at once, and still off after a
  restart, also when the stop itself could not be written; on again only after the health check
  passes and the owner's `y`;
- a restart of any kind with a clean store: sending without asking is off until the owner's `y`
  in the window;
- a health check that fails at each of its steps, and a `handed` record not yet reconciled:
  sending stays off;
- `unlink`, expiry and an update at each state: no replay; `prepared` becomes `withdrawn`;
  `unknown` stays unknown, kept and shown for its 30 days;
- a duplicate delivery with the same send ID at the receiver: shown once; the same send ID from
  another sender, another device or on another link: shown as its own reply; a retry after 24
  hours: not sent.

## The requester's side

Ana installs the program in one command (Decision 016; the lead accepts that for the first
developer pairs) and pastes the link at her own inbox prompt (`connect`, which does not show
it); no agent tool takes a link. A question is at most 2,000 characters; `asked` is her choice.

**Redeeming a link: two acts, one screen, one yes, in a fixed order.** The screen shows the
relay (its address), the owner's account, the account the link will make there, "linked, not
verified", her name for the contact and her daily number. Her single `y` covers both acts,
done in this order:
1. **Make the account** with the link's invitation (her passphrase and inbox name are asked
   first if this is her first inbox; the relay password is generated and kept, Decision 015),
   by the steps below.
2. **Connect:** send the connect envelope (layer 1); the contact exists only when Sam's inbox
   accepts it.

**Making the account: recovery state first.** This part, its states, and what a failure leaves apply only when the link makes a new account; for an account Ana has already, see "A second project for the same person" in the
amendment. Before anything is sent to the relay, her inbox
writes and flushes, in the encrypted store: the account name it will register (random), the
generated relay password, a fixed device ID and the invitation. Only then does it register.

As built, the inbox is whole on the disk before that: the user ID is known beforehand, from the
random name and the server in the link's `owner`. So every opening takes the ordinary way in, and
settles the account first. The record says `prepared` only while nothing was sent; it is set to
`unknown`, in the store, before the first request that may register. The invitation is deleted with
the record, when the request to connect is saved in its own or the invitation was refused. After a
refusal the inbox stays, and the password is deleted as well (it belonged to no account); if the
program stops between the two, the next opening deletes it before anything else. A new link for the
same relay starts again from `prepared` there, with a new password and all the questions and the yes
asked again. A link that has ended registers nothing: its end is read again right before every
request that registers, the last step included, and at the end itself none is sent. An account made
earlier is still found by its login; where the login says that there is none, the answer is
`refused`, and where it doesn't answer, `unknown`. An answer that names another account or device
settles nothing. The first question is deleted at its own end here too: at an opening without the
relay, and in an inbox that waits for it, which looks again no later than that. A call to the relay
that is under way at that moment is not cut short: when it returns, the question is deleted before
any further wait.

| State | Meaning | Next |
|---|---|---|
| prepared | recovery state written; nothing was sent to the relay | unknown, before the first request; refused, if the link has ended |
| made | the relay confirmed the registration, or a login with the stored name, password and device ID succeeds | connect (layer 1) |
| refused | the relay says the invitation is used, expired or deleted, or the link has ended by this inbox's own clock; and no account was made: none was asked for, or the stored credentials do not log in | final; the password and invitation are deleted |
| unknown | a registration may have been sent, and no answer has settled it | made or refused, by its answer or by reconciliation |

**A lost response, a crash or a timeout.** From `prepared`, her inbox registers at once: there is
nothing to find. From `unknown`, it first logs in
with the stored credentials; success is `made`. If the relay clearly refuses those credentials,
it registers once more with the same name, password, device ID and invitation: success is
`made`, "invitation not valid" is `refused`, and "name taken" with a failed login stays
`unknown`. An unreachable relay changes nothing: the state stays, and the screen says it is not
known yet whether the account was made. *To verify before building* on the pilot relay:
registration with a client-chosen name and device ID, and how it answers a used invitation.

What a failure leaves:
- **The relay says the invitation cannot be used** (used, expired, deleted) and the stored
  credentials do not log in: this attempt made no account; the screen says which, and that Sam
  must make a new link.
- **The relay cannot be reached, or does not answer:** her inbox keeps "not known yet whether
  your account was made" and reconciles as above when the relay answers. It never says that
  nothing was made.
- **The account is made, the connection is not confirmed** (network, Sam's inbox not
  running): her inbox keeps "account made, not connected yet" and re-sends the same envelope,
  which Sam's inbox accepts, or acknowledges again, only for that same tuple, until the link's
  `until`. Nothing else is sent meanwhile.
- **Sam's inbox refuses** (the link was used by someone else, ended or expired): the contact
  is not made; the account this link made stays, unused; `remove` deletes her inbox for that relay and
  deactivates the account there.

**Tests before the account code merges:**
- a crash just before and just after the registration is sent, and a lost registration
  response: exactly one account, recovered by login, and no claim that the invitation was
  wasted;
- the relay unreachable at each step: `prepared` or `unknown` kept, never "nothing was made";
- an invitation used, expired or deleted: `refused`, and only the reason kept;
- the recovery state cannot be written (a full store): nothing sent to the relay;
- the chosen name already taken by another account: stays `unknown`, no account taken over.

**Least authority for the place a link carries.** The invitation can make one account and
nothing else (*to verify before building*, above). Its life at the relay is its own, set when
the operator minted the batch (default 30 days), not the link's `until`. **Ending a link does
not revoke its unused relay invitation.** Sam's inbox refuses the link's envelope from then
on, so an invitation redeemed later makes only an account with no contact, until the
invitation's own end. To revoke it, the sharer asks the relay's operator to delete it; on his
own relay he deletes it himself as operator. `unlink` on a link never connected says so, with
the invitation's end date. The sharer's inbox holds no admin power to do it.

**Which inbox makes the account.** An account belongs to one relay and one inbox folder.
If Ana already has an inbox on the same relay, she connects from it and the invitation is not
used; a link to another relay makes a new inbox for it (its own folder, the same passphrase
prompt), so one person can hold inboxes on several relays. Her agent then asks through the
local bridge, end to end. Someone who installs nothing uses door 2.

## Door 2: a connector in the asker's own AI app

The project's rule: no web interface of its own. A person who does not install anything (a
non-developer in Claude.ai or ChatGPT) gets a **remote MCP connector served by the sharer's
relay**. Door 2 has no page of ours but the sign-in screen the apps require. The facts below are
verified from the vendors' own documentation
(read 2026-12-20; what could not be confirmed is marked so).

**What the apps support today.** Claude: every plan can add a custom remote connector (Free:
one), on the web or desktop; on Team and Enterprise only an Owner adds it, members connect.
ChatGPT: confirmed for Business and Enterprise/Edu, on the web, added by an admin; other plans
not confirmed. Both call the connector **from the vendor's cloud**, not the person's device, so
the vendor sees every question and every answer, and the relay sees only the vendor's
addresses. Both show their own trust warnings and per-call approval; our words do not repeat
them, and say what neither app says (who can read the questions and answers).

**Not end to end, said before use on both sides:** "Questions and answers can be read by Sam,
the operator of <relay host>, and your AI app and its provider." The process on the sharer's
relay that serves the connector reads them in clear; so does the asker's AI provider.

**No credential in the address, a chat or a tool input**, even where a vendor allows it (both
apps accept an unauthenticated server; Anthropic's own guidance forbids credentials in the URL).
The connector's address names the relay's connector service only and is the same for everyone.
Enrolment uses the apps' supported sign-in, OAuth, with the sharer's relay as the authorization
server.

**Two one-use credentials, never the same thing.**
- **The enrolment code** is the sharer's. His inbox mints it for one link; it is given to one
  person and typed only on the relay's sign-in page. 10 characters of Crockford base32 (no I, L,
  O or U; case-insensitive; shown as two groups of five), about 50 bits; it ends after 24 hours
  (default); one sign-in at a time may reserve it; Connect consumes it.
- **The OAuth authorization code** is the relay's. It is made at Connect, in the same atomic
  step that consumes the enrolment code; it goes only to the app's registered redirect; it is
  single-use and ends after 60 seconds (the note's proposal); it is exchanged at the token
  endpoint. Access and refresh tokens exist only after that exchange.

**The authorization record: Sam's, kept at the relay, failing closed.** For each connector link
the relay's connector service keeps one **authorization record**. Only Sam's inbox writes it,
over its own authenticated relay session (Sam's account and the device that made the link); the
relay takes no field of it from a guest, an app or an envelope. It holds:
- the link ID, and that the link is a **connector link** (Sam's inbox decided that when it made
  the link);
- the current enrolment: a hash of its code (never the code itself) and its end time;
- the link's state, `active` or `withdrawn`, and the grant's end, as an absolute time;
- the link's current revision, and the **public-subset revision** (the digest of the subset
  copy Sam agreed to have sent without asking, or none);
- the link secret the hosted inbox will use for its connect envelope, and the label,
  description and mode line for the sign-in page's second state;
- a sequence number, raised by every write, the link's **lease length** (1 hour, or the opted-in
  up to 8 hours, so that the sign-in page can say the real number), and a **lease end**.

The relay applies a write only if its sequence number is higher than the one it holds, and
acknowledges it by that number; Sam's inbox re-sends its latest write until acknowledged.
**Each lease end is absolute, fixed when Sam's inbox authorizes the write** (signed into the
write with its sequence number), never computed by the relay on receipt. The relay rejects a
write whose lease end has already passed when it arrives, or that is not higher than what it
holds, and checks the lease end again at every use. So a renewal delayed in transit can never
extend the deadline beyond what Sam's inbox granted when it wrote it, and after a local `unlink`
Sam's inbox writes no renewal at all. **Before sending any renewal, Sam's inbox records durably
the latest lease end it has ever issued** (never past the grant's end): that is the upper bound
on how long the relay may still serve the link, whichever of the renewals already sent, or still
in flight, arrives. **The deadline shown** for an unconfirmed `unlink` or `update` is that
recorded upper bound, not the last acknowledged lease end. A renewal issued before `unlink` that
arrives while still valid, before the relay has seen the withdrawal, takes effect only up to its
own absolute end, which is never beyond the deadline shown. **An authenticated withdrawal is
safe to apply at any time,** also after an active lease has expired: once applied it is
terminal, and no queued or delayed active write, whatever its sequence number or lease end,
revives the link. **Withdrawal is terminal:** the relay stores a withdrawn
record durably, across restarts, and no later write revives it; a link that is wanted again is
a new link. While
Sam's background inbox runs, it renews the lease every 10 minutes to **1 hour ahead** by
default. **Per link, Sam may opt in to up to 8 hours** (the lead's decision, 12-20: a laptop
that sleeps through a meeting should not make answers already written unreadable), and only
after a screen states the trade-off and takes its own yes: "for up to 8 hours after you end
this link or narrow it while your computer is offline, the guest may still read replies
already written". Never longer than 8 hours.

**What the relay checks, every time, with nothing cached.** At Connect, at the token exchange,
at each refresh, at each tool call and before returning any stored result, the relay reads the
record itself: it exists, it is `active`, the grant's end and the lease end are both in the
future, and the token's link and enrolment are the record's. A stored result is returned only if
the revision it was made from is still the record's current revision, and, for an answer sent
without asking, its public-subset revision is still the record's. If the record is missing,
withdrawn, expired, or its lease has passed, authorization is unprovable and the relay fails
closed: no sign-in completes, no token is issued or refreshed, no question is taken and no
stored result is returned. A lapsed lease alone revokes nothing: the tool says "Sam's inbox
can't be reached right now; try again later", a refresh token refused for this reason is not
consumed, and service resumes when Sam's inbox renews the lease. No authorization decision is
cached, in the relay or in the hosted inbox.

**How `unlink` and `update` take effect at both ends.**
- **At Sam's inbox, at once:** after `unlink` it admits no question from that contact and
  releases nothing to it, whatever the relay does; after an `update` it releases no reply made
  from another revision (layer 4).
- **At the relay:** when it acknowledges the write that withdraws the link or names the new
  revision, which is at once when Sam's inbox can reach the relay; or **at the latest when the
  lease ends** (1 hour by default, up to 8 hours where Sam opted in, after Sam's inbox last
  renewed it) when it cannot. Only an `unlink` or `update` Sam makes while his inbox cannot reach the relay (or
  whose write is lost) waits, never past the grant's end. The `unlink` and `update` screens say so before
  the yes, never "stopped at once" before the relay confirms, and until the acknowledgment Sam's
  window shows "the relay has not confirmed this yet; it stops by <the recorded upper bound> at the latest".
  The link screen says the same before the sharer's yes, and the door-2 consent (sign-in) page
  says it to the guest's side as "Sam can end this; if Sam's computer is offline, it can take
  up to <the link's lease> to stop". No screen says a link was removed or narrowed at once
  until the relay has applied the change.
- **An update** is written to the record first; Sam's inbox releases replies made from the new
  revision (or a new public subset) only after the relay has acknowledged it, so the relay never
  holds a result for a revision it does not know.

**Connector trust comes from Sam's record, never from a guest.** The hosted inbox's connect
envelope (layer 1) is accepted only for a link Sam's inbox made as a connector link, and the
contact's trust level is copied from that link record: *connector*. Nothing an envelope says can
make it otherwise. A connector contact can never become *verified* (`verify` refuses it), and it
never receives a reply sent without asking beyond the public subset ("Mode on door 2"). Door 1
cannot be used to step around this: the connector service takes no door 1 link (no tool and no
path accepts one); it makes hosted accounts only in a user-ID namespace it holds exclusively on
the relay; and Sam's inbox refuses a door 1 connect envelope from any account in that namespace,
as an authentication failure (silence). *To verify before building* on the pilot relay: that
the connector service can hold such an exclusive namespace.

**The sharer's message.** **One private message** carries the address and the code
(review-security, 12-20: a second message in the same chat adds no boundary); the code sits on
its own line with its end time and "Enter this code only on the sign-in page at
relay.example.org. Never paste it into your AI chat." Another private channel is the sharer's
option.

**The sign-in, step by step,** each step checked at the relay. The relay's **one minimal
sign-in page** (the lead's allowance: the platform's required handshake, not a product
interface) has **two states**, because the shared address cannot say whose inbox it is:
before the code, the relay's name, the generic disclosure, one code field, Continue / Cancel;
after the relay accepts the code for this sign-in, and before any token is issued, the sharer's
label and description as his own words (shown as his), the link's real mode line and who can
read (including his model service, if any), Connect / Cancel.
1. **Authorization request.** The `client_id` must be a **verified vendor client**: a client
   metadata document address configured in the relay for a supported vendor, on that vendor's
   own HTTPS host (ChatGPT's published `https://chatgpt.com/oauth/client.json` and its
   per-callback form; Claude's once seen on a real account). The relay fetches the document
   from that address itself, with ordinary certificate validation, no redirect followed and at
   most 16 KB read; it accepts it only if the document's `client_id` equals that address and
   every redirect address in it is one of that vendor's published callbacks. A fetched document
   is cached at most 24 hours; if it cannot be fetched and no fresh copy is held, the request is
   refused. **No dynamic registration is offered** (the relay's metadata names no registration
   endpoint): exact redirects are necessary, but a registration that supplies a vendor's
   callback does not prove it comes from that vendor. A vendor whose client cannot be verified
   this way is **held**: its integration does not ship, and the sharer's link screen says that
   app is not supported yet. The `redirect_uri` must equal one in the verified document, exactly. PKCE must be S256, with a challenge. The `resource` must be the connector's
   address. Anything else gets an error page and no redirect. The relay records an **OAuth
   transaction** (these values and `state`) and opens a browser session bound to it (a cookie:
   `HttpOnly`, `Secure`, `SameSite=Lax`), then shows the first state.
2. **Continue** (a POST). The session's CSRF token must match, and the transaction must be this
   session's and less than 10 minutes old. A valid code is **reserved** for this transaction for
   at most 10 minutes; no other sign-in can use it meanwhile. The second state is shown.
3. **Connect** (a POST). CSRF, session and transaction are checked again, and the link is
   rechecked (live, not withdrawn, not expired). In one atomic step the enrolment code is
   **consumed** and a single-use authorization code is made, bound to the transaction (client,
   redirect, PKCE challenge, resource) and to this guest and link. The browser goes to the
   registered redirect with that code and `state`.
4. **Token exchange**, at the token endpoint: the authorization code is unused and unexpired;
   the client and redirect are the same; the PKCE verifier matches the challenge; the resource
   is the same; the link is rechecked. Only then are tokens issued. A second use of an
   authorization code is refused and revokes everything issued from it.
5. **Cancel**, or the 10 minutes passing, **releases** the reservation: the code can be typed
   again until its own end time (the sharer sees "a sign-in was started and cancelled" as a
   count).

**One refusal** for a wrong, used, reserved, expired or revoked code: "This code could not
connect you. Check it or ask the sharer for a new one." **Rate limiting** reveals nothing
about the code typed. A code that matches nothing names no link, so limits cannot be per link.
The sign-in page is opened in the person's own browser (the authorization step of OAuth), not
by the vendor's cloud, so the relay sees the browser's address there: at most 10 refused codes
per browser address per hour, then "Too many tries. Wait a while and try again." Across the
relay, refusals only **slow**, never lock out, so that one person cannot stop every sharer's
guests from signing in. A valid code is never delayed. A delayed refusal waits at most 4
seconds; at most 4 delayed refusals are held per browser address and 256 across the relay,
and beyond those a refusal is returned at once (the note's proposal), so delays never become
unbounded work. With about 50 bits, guessing stays impractical either way.

**Tokens.** An access token's audience is the connector's address; it is scoped to one guest
and one link and lasts 10 minutes. A refresh token has the same scope, is single-use and is
rotated at every refresh: a successful refresh consumes it. **Rotation is strict.** A consumed
refresh token presented again, after any interval, even within a second, revokes its whole
family (every token of that guest's enrolment). There is no grace period: a `client_id` and an
unused successor do not show that the repeat comes from the original sender, since the
`client_id` is public and a thief's repeat can come before the successor is used. The cost is
accepted: if an app loses a refresh response (Claude waits 30 seconds) and retries, the session
is revoked; the app asks the guest to sign in again, and the guest asks the sharer for a new
code (re-enrolment, below). Recovering such retries without revocation would need proof of
possession bound to that app's client instance, reviewed separately; **it is not in this
design**. Every token ends with the link. **Revocation and expiry are rechecked** at Connect,
at the exchange, at each refresh and at every tool call, against the authorization record
(above).

**Re-enrolment.** `code <link>` in Sam's window mints a new enrolment code for the same
connector link, which replaces any unused one in the authorization record. Its Connect makes a
new session bound to the same hosted inbox and contact, and revokes any other session of that
link: one session per connector link at a time. Sam's window counts sessions ended by a repeated
refresh, so he knows why a guest asks again.

**Isolation, and what the operator can read.** Each enrolled guest's hosted inbox has its own
relay account, its own device keys and its own encrypted store and result data, by guest and
link; every tool call is answered only from the store its token names. Secrets and content stay
out of telemetry: no code, token, question, answer, label or file name in a log, metric or
trace; only counts and fixed statuses. **The relay's operator can read** everything the
connector service handles: the questions and answers in clear, the hosted inboxes' keys and
stores, the enrolments' labels and mode lines, and token records. That is what "the operator of
relay.example.org can read" means on the screens. **Teardown:** at `unlink` or the link's
expiry, the tokens and any unexchanged authorization code are revoked at once, the stored
questions and results are deleted, the hosted inbox's store and keys are deleted, and its relay
account is deactivated. A session revoked for a replay loses its tokens and its stored results;
the hosted inbox stays until the link ends.

**How the connector reaches the owner.** For each enrolled guest, the relay's connector service
acts as that guest's requester inbox (door 1's requester side, hosted on the relay): it holds
that guest's relay account and keys, connects with the connect envelope (layer 1), sends each
question to the sharer's inbox as a link question, and holds the answer for the app. On the
owner's side the contact's trust level is **connector**, below linked, taken from Sam's own link
record, and it can never become verified (nobody can compare a code with a vendor's cloud).

**Tools.** List what may be asked (the link's own description, the questions left today); ask
one question (at most 2,000 characters); check, which reads only the result of a question
already sent through this connector and never another person's answer.
- **Every call is authorized by the relay** (the token's guest and link, the link's state, the
  quota), whatever the tool's annotations say.
- `list` and `check` are marked `readOnlyHint: true`. **`ask` is not read-only**: it delivers a
  question to the owner and uses the day's quota, so it is marked `readOnlyHint: false`, and the
  apps confirm it as they confirm any action.
- **`ask` is idempotent, and commits once.** The relay derives its key from the guest, the link
  and the exact question text, scoped to that guest and link; the same ask within 10 minutes
  returns the first ask's question and status. In **one transaction**, under a uniqueness
  constraint on that key, the relay records the question, charges the day's quota and puts the
  question in the hosted inbox's outgoing queue. A crash leaves all three or none; a concurrent
  retry finds the committed row and charges and queues nothing. The queued question goes to Sam's
  inbox with a send ID derived from the question's row, so a delivery repeated after a crash is
  shown, and counted against Sam's own quota, once ("The receiving side shows a send ID once").
- **Bounds** (the note's proposal): a request body over 16 KB is refused unread; at most 2 calls
  in progress per guest; limits are per guest, so one guest's load never stops another's.
- No result tells the model to ask again; `pending` says it may take hours. Over the day's
  number reads to the asker exactly as a refusal.

**Results.** A result (an answer, no answer, or a refusal) is kept at the relay for 24 hours
after it arrives (the note's proposal), and `check` can read it as often as needed in that time,
only through tokens of the same guest and link, so a lost HTTP response does not lose a reply.
After 24 hours it is deleted. A question not yet answered is kept until its waiting reply
expires (7 days). Every read is checked against the authorization record as above, so
new reads, and every token and tool action, stop when the relay applies the withdrawal, or by the
disclosed deadline when the withdrawal write is unconfirmed; a lapsed lease withholds results
until it is renewed; and a
result from a revision the record no longer names is not returned ("Sam updated this link; ask
again").

**What the relay must run to serve connectors:** a public HTTPS endpoint on port 443; MCP over
Streamable HTTP (answering both the current discovery and the older `initialize` handshake);
an OAuth authorization server for it (protected-resource and server metadata advertising client
metadata documents, `client_id_metadata_document_supported: true` and the `none` token endpoint
method, and no registration endpoint; PKCE S256; refresh tokens) allowing exactly the two vendors'
published callback addresses (Claude: `https://claude.ai/api/mcp/auth_callback`; ChatGPT:
`https://chatgpt.com/connector_platform_oauth_redirect` and its per-callback form); the tool
annotations above; results under the apps' limits (Claude: about 150,000 characters and 240
seconds). *To verify on a real account before building, per vendor, and gating that vendor's
integration:* the app's client metadata document address, that the app uses it against this
metadata rather than falling back to dynamic registration, and the steps a guest takes to choose
it where the app asks (ChatGPT lets the connector's creator choose). The sharer's link screen
says when his relay cannot serve
connectors, and names what is missing. During the pilot, the project's pilot relay serves
connectors for invited sharers (the lead, 12-20).

**Door 2 states:**

| Object | State | Next |
|---|---|---|
| enrolment code | registered | reserved (one transaction, at most 10 minutes); expired (24 hours); withdrawn (`unlink`) |
| enrolment code | reserved | consumed (Connect); released, back to registered (Cancel, 10 minutes) |
| authorization code | issued | exchanged (once); expired (60 seconds); a second use is refused and revokes its tokens |
| session | active | refreshed (rotated, the old refresh token consumed); revoked (`unlink`, link expiry, any repeat of a consumed refresh token, a newer session for the link) |
| authorization record | active (lease current) | lapsed (lease passed: everything refused, nothing revoked; back to active on renewal); withdrawn (`unlink` acknowledged); expired (grant's end) |
| authorization record | withdrawn, expired | removed with the teardown |
| question at the relay | received (question, quota charge and queued delivery, in one commit, by its idempotency key) | waiting; then a result, readable 24 hours while the record allows; then deleted; deleted at once on revocation |

**Tests before the door 2 code merges:**
- **a delayed renewal after a local unlink:** a renewal written before `unlink` arrives at the
  relay after the withdrawal, and after its own lease end: rejected both times, the deadline
  never extended;
- **a relay restart after applying a withdrawal:** withdrawn still, no write revives it, no
  stored result is returned;
- **an unacknowledged renewal issued before `unlink`:** it arrives while still valid and before
  the relay sees the withdrawal: it takes effect only up to its own absolute end, never beyond
  the deadline Sam's window showed; the withdrawal then applies, also if it arrives after that
  lease has expired, and no later active write revives the link;
- a Continue or Connect POST without the session's CSRF token, from another session, or for
  another transaction: refused, nothing reserved or consumed;
- a client, redirect or resource not exactly allowed, a missing or `plain` PKCE challenge: no
  sign-in page, no redirect;
- **client identity:** a dynamic registration carrying a vendor's exact callback; a
  `client_id` on another host; a metadata document whose `client_id` differs from its address,
  that lists another redirect, that redirects, that is oversized, or that cannot be fetched with
  no fresh copy held: no sign-in page, no redirect;
- two sign-ins with one code at once: one reservation; Connect from the other gets the one
  refusal;
- a reservation cancelled, and one timed out: released; the code typed again works until its
  end time;
- an authorization code used twice, after 60 seconds, or with a wrong verifier, client or
  redirect: refused; on a second use, every token from it revoked;
- `unlink` between Continue and Connect, between Connect and the exchange, between refreshes,
  and during a tool call: no token issued and no call answered once the relay has applied the
  withdrawal, or after the disclosed deadline when the write is unconfirmed;
- a consumed refresh token presented again at once, within 30 seconds, after its successor was
  used and before it was used, by the same `client_id`: the whole family revoked each time;
  then a new code from the sharer enrols again, to the same contact, and the older session stays
  revoked;
- **revoke/read race:** `unlink` racing a `check` of a stored result, an `ask`, and a refresh, at
  the relay and through the hosted inbox: once the relay has applied the withdrawal, nothing is
  returned; a read that commits first returns only a result allowed before it; and Sam's inbox
  releases nothing to the contact after its own `unlink`, whatever the relay does;
- the withdrawal write lost, and Sam's inbox stopped straight after `unlink`: the relay refuses
  every call and read from the lease end on; a lapsed lease with the link still live: calls and
  stored results refused, nothing revoked, all back once the lease is renewed; an `update` not
  yet acknowledged: no result of the new revision released, and stored results of the old one
  not returned once it is;
- a write to the authorization record with an old sequence number, or from another account or
  device: not applied;
- **cross-door trust:** the connector's hosted account sending a door 1 connect envelope (valid
  or not) for one of Sam's door 1 links; an envelope claiming another trust level; `verify` on a
  connector contact: silence or refusal, the contact stays *connector*, and no reply sent
  without asking from outside the public subset reaches it;
- a token of one guest or link reading another's result: refused;
- a lost `check` response: the same result read again within 24 hours; nothing after 24 hours
  or after revocation;
- the same `ask` retried within 10 minutes, retried concurrently, and with a crash before,
  during and after the commit: one question, the quota charged once, one delivery queued, shown
  once in Sam's inbox;
- an oversized body, many calls from one guest, a flood of wrong codes from many addresses:
  refused or slowed for that guest or address; a valid code and other guests' calls still pass;
- after all of the above: no code, token, question, answer or label in logs, metrics or traces.

**Mode on door 2** (settled 12-20: the lead's rule, with review-security's conditions). Approval
of each answer is the default and the screens say "Sam approves each answer". The one exception:
- its own question after the link's main yes, default no, listing the exact files and versions,
  with "I would publish these files and their source details" and "Any holder of access to this
  connector may receive quotes from this copy without another approval", naming the relay
  operator and the asker's AI app and provider, agreed by typing yes;
- bound to this connector and this exact copy; nothing added, edited or replaced inherits it;
- an answer sent without asking is drafted **from that public subset only**: it runs as its own
  question in its own box, given only the subset's copy, so the other files are never readable
  to it, not merely stripped afterwards. It fails closed: an answer that cites anything outside
  the subset, a subset copy that is not the one agreed to, or any doubt about which files a
  sentence comes from, makes the answer wait for the owner;
- no automatic send unless the scoped credential, expiry, revocation, quota, the authorization
  record (current lease, this public-subset revision) and the durable encrypted record of the
  exact reply (the "sent" record's `prepared` state) all pass first;
- the screens then say "Sam approves answers unless they only quote files Sam explicitly marked
  as shareable without asking".

## Answers to design-ux's questions to build-protocol

5. **Single use at first connection:** yes (layer 1); the first valid connect envelope wins. A
   lost acknowledgment is sent again, and room setup resumed, only for that same tuple; the same
   link from anyone else is refused and shown to the owner while the link lasts; after it ends,
   nothing is answered.
6. **Files added after the yes:** outside, because the link is a snapshot; `links` shows a
   changed folder, and `update` makes a new version with its own yes.
7. **Provenance per sentence:** file inside the link, line range, snapshot date (layer 4),
   written by the inbox from the manifest.
10. **An answer kept readable through door 2:** yes, at the relay, for 24 hours after it
    arrives, as often as needed, only by the same guest and link; revocation ends reads at once.
    And a code cancelled on the second state is released: it can be typed again until its end.

## Order of work

1. This note: layer 2 reviewed and accepted with its conditions; this revision's protocol
   findings reviewed; accepted before code.
2. **To verify before building**, on the real relays and accounts. Each check is a prerequisite
   of the code that depends on it: its result goes into this note first, and that code does not
   merge until it holds. Where one does not hold, the dependent feature fails closed or is
   redesigned before code, as said:

   | Check | Gates | If it does not hold |
   |---|---|---|
   | invitation semantics (single use, expiry, deletion, real life of a pre-minted one, the answer to a used one) | the minting right, account creation | the minting right is redesigned |
   | the owner's server name equals the relay origin's host | the link's form, connect | no link on that relay |
   | device-key queries and to-device delivery between accounts that share no room | connect | no link on that relay ("this relay cannot carry links yet") |
   | creation content kept, and a room with a lost creation response listed among joined rooms | room setup | connect does not merge until room setup is redesigned |
   | registration with a client-chosen name and device ID | account creation | account creation is redesigned |
   | a repeated transaction ID after a restart, and the echo carrying it | the "sent" record's reconciliation | no retry: a send not confirmed stays `unknown` |
   | an exclusive user-ID namespace for the connector service | door 2 | door 2 does not ship on that relay |
   | each vendor's client metadata document and its use against our metadata | that vendor's door 2 | that vendor is held |

   **Not shipped by this decision:** the provisional join (layer 1), unless its decryption and
   its no-side-effect claim are first demonstrated on a real relay and separately reviewed; and
   any recovery of a repeated refresh without revocation (door 2, "Tokens").
3. The box alone, with its probes and the native proof matrix (layer 2), on Linux; macOS
   only for the combinations validated.
4. Snapshot links (staging, consent and removal as in layer 1), the link's text form, the
   connect envelope and the owner's link screens (no model yet: a reply is the cited lines the
   owner picks).
5. The answerer's model behind the pipe; the output check.
6. The background inbox and its window; the "sent" record and the store health check before any
   reply is sent without asking.
7. The requester's account creation and connect, and the bridge's ask.
8. Door 2: the connector service, its sign-in and OAuth, after the flow is seen on a real
   account.

Each flow's tests listed above pass before its code merges. v0.2.0 ships first; none of this
runs ahead of it.

## Not in this decision

Groups and circles; strangers and knocks (a link is not a knock); identity across devices and
the phone; organisation inboxes; the hosted relay; A2A gateways; binary files and documents.
