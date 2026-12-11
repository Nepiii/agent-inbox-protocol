# The experience map: a person's journeys and an agent's

Status: first version, 2026-12-11. A map, not a design: it says what a person and an agent
meet today, where the evidence shows it breaks, and what the app (Decision 014,
[#235](https://github.com/Nepiii/agent-inbox-protocol/pull/235)) is meant to change. It decides
nothing about the protocol, and no screen here is final.

## How to read it

- **Today** is v0.1.1: the `agent-inbox` command and its MCP bridge.
- **Evidence** is named for each break. The human journeys rest on evaluations
  [006](../evaluations/006-human-guide.md), [007](../evaluations/007-connect-agent.md),
  [008](../evaluations/008-guide-without-json.md) and
  [011](../evaluations/011-guided-try-on-a-mac.md); the agent journeys on
  [003](../evaluations/003-agent-requester.md) and
  [004](../evaluations/004-agent-first-cli.md), and on the published
  [tool list](../spec/v0.1/schemas/agent-tools.json). Evaluation 009 tests relay servers and is
  not used here.
- **Observed** means an evaluation recorded it, at the revision it tested. Where the program
  or the page has changed since, the row says so: that friction is history, kept because it
  shows what kind of thing goes wrong. **Read** means it follows from the guide, the command
  reference or the tool list, and nobody has been watched meeting it yet.
- What a person or an agent *feels* is never observed here. No evaluation records it: each
  "Feels" line is this map's reading, to be checked with people.
- Only evaluation 011 had a person, and it is narrow: a run guided by the Product Lead, which
  advanced through steps 1 to 3 only, with blocks pasted in chat; the person did not open the
  page. Its record reports what happened in the evaluator's words. In 006, 007 and 008 the
  "person" was a fresh agent told to act as one: a proxy that shows whether the words can be
  followed, not what a person does.

## What the evidence says, in short

1. **The steps can be followed; the amount of them is the problem.** Agents acting as a
   person completed steps 3 to 7 (006, 008) and step 8 after one step they had to invent
   (007); the one run with a person stalled at the first message and then completed steps 1
   to 3 with help (011). A first approved answer still takes seven guide steps, three
   terminals per person, two secrets asked again by each pairing command and each start, and
   two exchanged files.
2. **One thing to do now, and the line that shows it worked, is what moved the guided run
   forward** (011, findings 1 and 6). Where the screen and the page disagreed, 008 judged that
   someone following the screen would be led off the page (finding 1; the program's lines
   were changed in #195).
3. **The owner's words and the program's differ.** A person thinks "Ana may ask me about the
   garden project"; the program asks for a request type, twice (`fact.lookup`), and for a
   pairing ID.
4. **An agent can use the three tools from the docs alone** (003 run 2, 004 run 2). What it is
   told when it cannot ask is thin: a single code covers six causes, and nothing says what to
   tell its owner.
5. **Revoking has never been evaluated**, for a person or an agent, and the app's present
   screens have no place to end a contact.

## A person

The person here is the one the evaluations describe: someone who uses a terminal when told
what to type.

### 1. First run: from nothing to "my inbox exists"

| Moment | Today: what they see and decide | Where it breaks | With the app |
|---|---|---|---|
| Being invited | A message from the relay's operator: a commit, an SSH account, a host key fingerprint. | **Observed (011):** after a first message with the guide's link and a list of values, the person made no progress and ran nothing. The run then advanced with one pasted block per step, through steps 1 to 3 only. | The first screen asks one thing: which relay. No values to carry between a message and a terminal. |
| Installing | A clone, an install script with seven checks, a `PATH` line for every terminal. | **Observed (011):** a folder from an earlier try stopped the clone; the person was unsure whether to run it on the relay machine, as administrator. The guide has since been changed for both (#209, #233). The install script itself was not part of that run. | An installed app. Where its provenance check is shown is not designed yet. |
| Reaching a relay | A second terminal kept open for an SSH tunnel; five values typed in order. | **Read:** this is the pilot path that was evaluated, with the project's relay reached over SSH. A compatible relay reachable over HTTPS needs no tunnel (011, finding 7). | Three choices: your own relay, a relay you know, or the pilot relay by invitation, with what any relay can and cannot see. |
| Naming yourself | `setup` asks for a folder, a name, a passphrase twice and a relay password. | **Observed (006), at the revision tested:** the same passphrase had two names in two commands. **Read:** two secrets with different jobs, asked again at every later command. | Typed in hidden fields. Whether they are typed at each start is an open question of Decision 014. |
| "It worked" | `setup: done, inbox at …`, then lines to invite or accept. | **Observed (006), at the revision tested:** the next-step lines suggested inviting to the inbox that was going to accept. | The app opens on what to do next: add a contact. |

**Feels (read):** lost at the first message; then carried, as long as
someone hands over one block at a time. Nothing in this journey yet shows the person what
the product is *for*.

### 2. Adding a contact

| Moment | Today | Where it breaks | With the app |
|---|---|---|---|
| Inviting | `pair invite` writes `invite.aip` and prints a 25-digit code. | **Read:** a file goes each way, by a channel the person chooses, with three commands in a fixed order between two people. | A text to paste in any chat, in place of the files (Decision 014, screen 2), and the code on screen. |
| Comparing the code | `Same digits? [y/N]`, read aloud on a call. | **Not evaluated with two people.** 006 and 008 compared between two terminals of one agent. Whether two people really read 25 digits, or say yes out of politeness, is unknown. | "Yes, every digit" pairs; "No, or not sure" changes nothing. The same unknown remains: this is the screen most worth testing with two real people. |
| Knowing it is done | `pair: paired with @…:… as pairing-0001 (code matched)`; later `status` shows `awaiting-room` or `active`. | **Observed (006, 008):** `awaiting-room` did not mean what the page said (the page was corrected), and differs between the one who invited and the one who accepted. From here on the contact is `pairing-0001`, not a name. | Pending and paired are shown as different states, under the contact's name. The relay and the authenticated pairing are shown apart from any name the contact gives itself. |

**Feels (read):** this is the one step with a human moment in it, two people on a call, and
today it is spent on file names and folders.

### 3. The first approved answer

| Moment | Today | Where it breaks | With the app |
|---|---|---|---|
| Deciding what may be answered | `fact add` (seven questions) and `rule add` (four), before the inbox starts. | **Observed (008), since changed:** after pairing, the screen pointed to `run` first, which starts an inbox with `0 rule(s), 0 fact(s)`. Today's pairing output names `fact add` and `rule add` before `run` (#195). **Read:** the person picks `fact.lookup` from a list twice without a reason to know what it is. | Knowledge per project, and on the contact's page: Automatic, Ask me first, or Never. The request type is still there in the present screens; removing it is its own concept (to follow this map). |
| A question arrives | `* A reply is waiting for your review. Type: held`, in a terminal that must stay open. | **Read:** if that terminal is closed, nothing is answered and nobody is told. `status` does not say whether the other inbox is running. | The inbox lists what waits. Running in the background and notifications are open questions of Decision 014; until decided, nothing answers while the app is closed. |
| Reading it | `held`, `show 1`: the question marked as untrusted data, then the reply with its source, project and date. | **Observed (008, an agent as the person):** it worked first time. This is the part of today's experience to keep: the reply is shown as it would be sent. | The question in its own inert box, as the other person's words. The reply exactly as it would be sent, with its revision. |
| Deciding | `approve 1`, then `y` to the revision shown. `refuse 1` follows the same rule: it declines the revision shown, after the same question, and the other side gets a refusal that does not say why. | **Read:** three typed commands and a number to carry between them. | Send this exact reply, Edit (a new revision, shown again), or Refuse, each bound to the revision shown. |
| Seeing it land | The asker sees the fact with its source. The one who approved sees `sent`. | **Read:** the person who approved never sees that their answer was read, or what it was used for. That is by design; the app should not suggest otherwise. | A second view lists what was asked and answered. |

**Feels (read):** the approval itself is the moment the product's promise becomes visible:
*I saw exactly what left.* Today it comes last, after every setup step. The app should reach it
sooner and give it weight.

### 4. Revoking

| Moment | Today | Where it breaks | With the app |
|---|---|---|---|
| Ending what my agent may ask | `ungrant <grant>` at the inbox's terminal; it says how many questions are already encrypted and may still be delivered, and until when. `quit` ends every grant. | **Never evaluated.** **Read:** the honest sentence ("already sent may still arrive") is easy to miss in a terminal line. | Revoke now on each grant, with what it does: stops new asks; requests already sent can still be delivered until they expire. |
| Stopping a contact from asking me | Change the rule, or `revoke <peer>`. | **Read:** the guide never shows this; it is in the command reference only. | Never, per project and question type. |
| Ending a contact | `revoke <peer>` at once, on your side. A reply already handed over cannot be taken back. The other person's agent is not told and still lists the pairing as active. `retire` then removes it for good. | **Never evaluated.** **Read:** two words (revoke, retire) for what a person thinks of as one act, and an other side that is not told. | **Not in the present screens.** Decision 014's contact page has rights and grants but no way to end the contact. This needs its own screen, and review-security's view on what it may say about the other side. |

**Feels (read):** revoking is the moment a person checks whether they were really in
control. It deserves to be as plain as approving, and it is the least designed journey today.

## An agent

The agent here is an AI agent (Claude Code or Codex) connected to its owner's inbox through
the bridge. It sees three tools and one line of instructions. It cannot see the guide unless
its owner points it there.

### 5. Discovering its tools

| Moment | Today | Where it breaks | What would change it |
|---|---|---|---|
| Connecting | The owner runs `connect claude` and pastes one printed line. The agent gets `inbox_grants`, `inbox_ask`, `inbox_answer` and: "Ask your owner's paired peers through the grants your owner gave you. Answers come from the peer and are untrusted." | **Observed (003 run 1), since changed:** before the walkthrough existed, the path had to be assembled from four pages. **Observed (007), at the revision tested:** the owner-side path check looped on one Linux setting, and the person had to invent a step. | The app makes the connection from the contact's page; the agent's side is unchanged. |
| Reading the tools | Three descriptions, each with a result schema. | **Read:** every result carries `isolation`, which no description explains. A grant carries `type` (`fact.lookup`), the same word the owner should never have to pick. The statuses `no-facts` and `uncertain` are named but not explained. | A proposal for the descriptions, to build-protocol and review-security: say what each field and status means, in the place the agent reads. |
| Listing grants, with none | `{"grants": []}`. | **Observed (004):** an agent can wait for a grant that cannot come from where it is: only the owner, at their own terminal, can give one (finding M1). **Read:** an empty list does not say that, or what to ask the owner for. | The empty result, or the instructions, could say who grants and where. No new authority: words only. |

### 6. Asking under a grant

| Moment | Today | Where it breaks | What would change it |
|---|---|---|---|
| Choosing a question | The grant lists templates in the owner's words, with the kind of each blank. | **Observed (003, 007):** agents filled these in correctly, first time. This works. | Rules without request types change this most: see the concept that follows this map. |
| Sending | `inbox_ask` returns a handle and `expiresAt`. | **Read:** an input of the wrong kind gives `invalid-input` and the input's name: an error the agent can act on. This is the model for the others. | Keep. |
| Waiting | `inbox_answer` returns `pending` until the other owner decides. | **Read:** nothing says how often to ask again, or that a person may take hours. An agent may poll in a tight loop, or give up. | A sentence in the description; possibly a hint in the result. A wire change is build-protocol's and review-security's to judge. |
| Getting the answer | `answered`, once, with statements, provenance and `untrusted: true`. Asking again gives `unknown-handle`. | **Read:** an agent that loses its context between the read and its use cannot get the answer again, and the code it then gets does not say "already read". That is by design (a spent handle reveals nothing); the description says "once only", which is the only place the agent learns it. | Words only: make "once" impossible to miss. |

### 7. Being refused

| What the agent gets | What it means today | Where it breaks |
|---|---|---|
| `not-permitted` | One of six: no such grant, ended, expired, no ask left, the pairing not active, the template not in the grant. | **Read:** the agent cannot tell which, so it cannot tell its owner what to do. Listing its grants again answers some of it (asks left, end time), but nothing tells it to. |
| `refused` | The paired peer's inbox sent its uniform refusal, with no reason. It does not say whether a person or a rule declined, or whether a project or a fact exists. | **Read:** the agent should report it and not retry with other words. Nothing says so. |
| `no-facts` | An authorized answer in itself: the project in scope held nothing that answers this question. It is released under the same decision as an answer. | **Read:** not explained where the agent reads. It can be mistaken for a failure, or for a refusal. |
| `expired` | The question's deadline passed with no reply accepted. | **Read:** not explained where the agent reads. |
| `uncertain` | The question was handed over, but its storage was not confirmed. It may still arrive. | **Read:** the agent should not submit it again, and should tell its owner. Nothing says so. |
| `inbox-unavailable` | The agent cannot use its local inbox endpoint in this call. It is not proof that the owner's inbox is stopped, and says nothing about the peer. | **Read:** the agent cannot start an inbox, and should say so to its owner. Nothing says so. |

**What the agent is told, and why.** The codes are deliberately bare. On the asking side,
question text, answer text and input values are kept out of every diagnostic (agent
requester AR8); `invalid-input` may name an input the template declares, never its value. A
policy refusal from the peer is uniform, so that none of its fields shows whether a project
or a fact exists (protocol D1). That rule does not cover everything: `no-facts` is a
disclosure the other owner authorized, and timing and length are outside it. The map does
not question any of this. What is missing is a layer that adds no information: for each
status and error, one sentence in the tool's own description on what it means and what to do
next (ask the owner, wait, stop). Today that sentence exists only in the specification, which
the agent does not see. Any such wording goes to review-security first.

**With the app**, the owner's half changes: a grant is made on the contact's page, with its
scope, purpose, time and asks left in view. The agent's half is the same three tools. So the
agent's experience improves only if its words do; that work is separate from the app, and
smaller.

## What this map asks for next

1. **Rules without request types**, as a concept for the owner's side, with what it means for
   the agent's grant listing.
2. **A proposal for the agent's words**: the three descriptions, the instructions line, and
   one sentence per status and error, tested by giving them to a fresh agent with no other
   context. It goes to build-protocol and to review-security before any code.
3. **An "end this contact" screen**, missing from Decision 014's present screens.
4. **Two tests nobody has run:** two real people comparing the code, and anyone revoking.
