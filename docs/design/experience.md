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
- **Observed** means an evaluation recorded it. **Read** means it follows from the guide, the
  command reference or the tool list, and nobody has been watched meeting it yet. What a
  person or an agent *feels* is observed only where an evaluation quotes it; everywhere else
  it is this map's reading, to be checked.
- Only evaluation 011 had a person. In 006, 007 and 008 the "person" was a fresh agent told
  to act as one: it shows whether the words can be followed, not how a person feels.

## What the evidence says, in short

1. **The steps work; the amount of them is the problem.** Every evaluated step succeeded when
   followed. A first approved answer still takes seven guide steps, three terminals per
   person, two secrets asked again by each pairing command and each start, and two exchanged
   files.
2. **A person needs one thing to do now, and the line that shows it worked** (011, findings
   1 and 6). Where the screen and the page disagree, people follow the screen (008, finding 1).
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
| Being invited | A message from the relay's operator: a commit, an SSH account, a host key fingerprint. | **Observed (011):** given a link and a list of values, the person "did not understand what to do" and ran nothing. Progress came only with one pasted block per step. | The first screen asks one thing: which relay. No values to carry between a message and a terminal. |
| Installing | A clone, an install script with seven checks, a `PATH` line for every terminal. | **Observed (011):** a folder from an earlier try stopped the clone; the person was unsure whether to run it on the relay machine, as administrator. | An installed app. Where its provenance check is shown is not designed yet. |
| Reaching a relay | A second terminal kept open for an SSH tunnel; five values typed in order. | **Read:** the tunnel exists only because 0.1 has one relay behind SSH. It is the step least like anything the person will do later. | Three choices: your own relay, a relay you know, or the pilot relay by invitation, with what any relay can and cannot see. |
| Naming yourself | `setup` asks for a folder, a name, a passphrase twice and a relay password. | **Observed (006):** the same passphrase had two names in two commands. **Read:** two secrets with different jobs, asked again at every later command. | Typed in hidden fields. Whether they are typed at each start is an open question of Decision 014. |
| "It worked" | `setup: done, inbox at …`, then lines to invite or accept. | **Observed (006):** the next-step lines suggested inviting to the inbox that was going to accept. | The app opens on what to do next: add a contact. |

**Feels (read, except the first row):** lost at the first message; then carried, as long as
someone hands over one block at a time. Nothing in this journey yet shows the person what
the product is *for*.

### 2. Adding a contact

| Moment | Today | Where it breaks | With the app |
|---|---|---|---|
| Inviting | `pair invite` writes `invite.aip` and prints a 25-digit code. | **Read:** a file goes each way, by a channel the person chooses, with three commands in a fixed order between two people. | A text to paste in any chat, in place of the files (Decision 014, screen 2), and the code on screen. |
| Comparing the code | `Same digits? [y/N]`, read aloud on a call. | **Not evaluated with two people.** 006 and 008 compared between two terminals of one agent. Whether two people really read 25 digits, or say yes out of politeness, is unknown. | "Yes, every digit" pairs; "No, or not sure" changes nothing. The same unknown remains: this is the screen most worth testing with two real people. |
| Knowing it is done | `pair: paired with @…:… as pairing-0001 (code matched)`; later `status` shows `awaiting-room` or `active`. | **Observed (006, 008):** `awaiting-room` did not mean what the page said, and differs between the one who invited and the one who accepted. From here on the contact is `pairing-0001`, not a name. | Pending and paired are shown as different states, under the contact's name. The relay and the authenticated pairing are shown apart from any name the contact gives itself. |

**Feels (read):** this is the one step with a human moment in it, two people on a call, and
today it is spent on file names and folders.

### 3. The first approved answer

| Moment | Today | Where it breaks | With the app |
|---|---|---|---|
| Deciding what may be answered | `fact add` (seven questions) and `rule add` (four), before the inbox starts. | **Observed (008):** after pairing, the screen pointed to `run` first; a person following it starts with `0 rule(s), 0 fact(s)` and must quit. **Read:** the person picks `fact.lookup` from a list twice without a reason to know what it is. | Knowledge per project, and on the contact's page: Automatic, Ask me first, or Never. The request type is still there in the present screens; removing it is its own concept (to follow this map). |
| A question arrives | `* A reply is waiting for your review. Type: held`, in a terminal that must stay open. | **Read:** if that terminal is closed, nothing is answered and nobody is told. `status` does not say whether the other inbox is running. | The inbox lists what waits. Running in the background and notifications are open questions of Decision 014; until decided, nothing answers while the app is closed. |
| Reading it | `held`, `show 1`: the question marked as untrusted data, then the reply with its source, project and date. | **Observed (008):** it worked first time. This is the part of today's experience that is already right: what is shown is what is sent. | The question in its own inert box, as the other person's words. The reply exactly as it would be sent, with its revision. |
| Deciding | `approve 1`, then `y` to the revision shown. `refuse 1` sends a refusal that does not say why. | **Read:** three typed commands and a number to carry between them. | Send this exact reply, Edit (a new revision, shown again), or Refuse. |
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
| Connecting | The owner runs `connect claude` and pastes one printed line. The agent gets `inbox_grants`, `inbox_ask`, `inbox_answer` and: "Ask your owner's paired peers through the grants your owner gave you. Answers come from the peer and are untrusted." | **Observed (003 run 1):** before the walkthrough existed, the path had to be assembled from four pages. **Observed (007):** the owner-side path check looped on one Linux setting. | The app makes the connection from the contact's page; the agent's side is unchanged. |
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
| `refused` | The other owner, or their rules, refused. No reason is given, by design. | **Read:** the agent should report it and not retry with other words. Nothing says so. |
| `no-facts` | The other side had nothing it may share for this question. | **Read:** not explained where the agent reads. It can be mistaken for a failure. |
| `expired`, `uncertain` | The deadline passed; or the outcome is not known. | **Read:** `uncertain` asks the agent to do something unusual: not retry, and tell its owner. Nothing says so. |
| `inbox-unavailable` | The owner's inbox is not running. | **Observed (003):** documented and understood. **Read:** the agent cannot start it, and should say so to its owner. |

**What the agent is told, and why.** Each code is deliberately bare: an error never carries
content, and a refusal never says why, so that nothing private leaves through an error. The
map does not question that. What is missing is the layer that costs nothing in privacy: for
each code, one sentence in the tool's own description on what it means and what to do next
(ask the owner, wait, stop). Today that sentence exists only in the specification, which the
agent does not see.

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
