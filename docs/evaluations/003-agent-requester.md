# Evaluation 003: can an AI agent ask through the MCP bridge from the public docs alone?

> **Correction, 2026-12-24.** The agent was started from inside a project session, which may also
> have given it project material. "No project context", as written below, is not established, and
> what this evaluation says about guessing is weaker evidence than it reads. The recorded steps and
> results are unchanged.

Status: done, 2026-12-04, two runs. Run 1: **yes, with one workaround the docs did not
describe** (the socket path limit), and one owner set up twice. Run 2, after the fixes
were live: **yes, from the docs alone**, in about 6 minutes, with no workaround and no
code, test or script read.

## What was tested

[Evaluation 002](002-agent-onboarding.md) showed that a fresh agent can drive the
command line from the docs. The protocol's main promise to agents is different: an agent
asks another owner through its own owner's inbox, over the MCP bridge
([agent requester](../spec/v0.1/agent-requester.md), configuration C on one machine).

- **The agent:** a fresh Claude subagent with no project context, given only
  `https://agentinboxprotocol.com` and `https://github.com/Nepiii/agent-inbox-protocol`.
- **The task:** connect itself as an agent requester through the MCP bridge to a local
  owner. Ask one question that the answering owner's rules answer automatically, and
  one that needs approval. Report. It could drive both owners itself, following the
  documented owner steps. It could not change its own harness's MCP configuration, so
  it could act as the MCP client itself.
- **Rules:**
  - a new, empty scratch directory and nothing else on the machine;
  - synthetic data, and only throwaway secrets it generated, supplied as the docs say;
  - network access only to GitHub, the website and what the documented build names;
  - no `sudo` and no new OS accounts;
  - follow the docs as written, and record every guess, error and reading of code.
- **The revision:** two things, identified separately. The website: release 8, which
  the deploy helper confirmed live as commit `22076c1`, with the post-deploy check
  finding all 35 published files byte-identical to that build. The code: the agent's
  clone, whose head it reported as `22076c1`. What follows is synthetic evidence from the
  agent's report, kept as a record of that run; its transcript is not published.

## Run 1 (before the fixes)

**Outcome.** In about 13 minutes, including a 1 min 42 s build, both questions got their
documented outcome:

- **The automatic one:** `delivery-date`, a `fact.lookup`, came back `answered` within
  5 seconds, with its source and `"untrusted": true`.
- **The approval one:** `invoice-status`, a `billing.question`, was held. Bob ran
  `held`, `show` and `approve`, and the agent's next `inbox_answer` returned `answered`.

The agent read no code, tests or scripts. It acted as the MCP client with a short script
speaking JSON-RPC to `agent-inbox bridge` over standard input and output. The grant
confirmation, the three tools, the result shapes and the error messages all matched the
specification.

**Path taken.** `/llms.txt` → `/llms-full.txt` → the quickstart, the CLI reference's
sections "Driving agent-inbox from an agent or a script" and "An AI agent asking through
the inbox", and the agent requester specification with its example templates.

**Findings, worst first.**

| # | Finding | Effect | Fix |
|---|---|---|---|
| H1 | The endpoint's socket path may be at most 107 bytes, and the docs suggested no place for it. Inside the agent's deep working directory none fitted. `run` refused the path only after it had started and logged in, then exited. | About 6 minutes, plus H3. The agent built its own sandbox wrapper to shorten the path, which no doc describes; an agent without that skill would have stopped. | The docs say how to check a candidate directory (the runtime directory is often a good parent; the length; the ownership rule) and to choose another short directory of one's own otherwise. Since #94, the program also refuses a path that is too long at once, before the store is opened or any secret is asked for. |
| H2 | No single walkthrough for an agent requester. The path had to be assembled from the quickstart, two CLI sections, the specification (one grant per request type) and the example templates. The MCP wire format (newline-delimited JSON-RPC; each result as `structuredContent` and as text) was not shown. | Assembled without much cost by this agent, but nothing said how. | A new page, [quickstart for an AI agent](../guide/agent-quickstart.md), with the bridge command and an example exchange, linked from the quickstart and the CLI reference. |
| H3 | When the documented throwaway-secrets launcher ends, including on a failed step, that owner's store cannot be opened again; the docs did not say what to do then. | About 3 minutes to start the owner again and pair again. | The CLI section says: a new directory, `init`, pair again, and use the new pairing ID. |
| H4 | Each side numbers its own pairings, so after pairing again the two sides' IDs differed, while the quickstart said to copy the example rules "as it is". | About 1 minute here; a mismatch is silent otherwise. | The quickstart says the IDs can differ and a rule names the ID its own side printed. |
| H5 | A follow-up on the owner's approval screen. | Pending. | The walkthrough asks the owner to decide on the reply as shown, and to refuse any reply they would not share with this peer for this request type and project. |
| H6 | A parent-directory check refused a directory that was accepted elsewhere. | None here; unexplained at the time. | The CLI reference now states the rule exactly. |
| H7 | Port 8008 was taken on the machine. | None: the message said so, and `--port` worked. | The quickstart mentions `--port` and using that port in `--relay`. |

**Worth keeping.** `/llms-full.txt`: the whole documentation in one fetch. The agent
recipe in the CLI reference, with its launcher. Exact expected output and precise error
messages. The grant confirmation, which shows the template text, the input grammar, and
that every input value is sent to the peer. The owner's terminal lines for an agent's
asks carry identifiers only.

**Entry point.** `/llms.txt`, then `/llms-full.txt`. Its "AI agents asking" entry led to
the specification, which is a contract rather than a how-to; there was no start-here
page for an agent requester. The new page is that page.

## Run 2 (after the fixes)

The same brief, a new agent and a new scratch directory. The website: release 9, which the
deploy helper confirmed live as commit `bc08acb` (#84), with the post-deploy check finding
all 36 published files byte-identical to that build. The code: the agent's clone, head
`bc08acb` as it reported. What follows is synthetic evidence from the agent's report; its
transcript is not published.

**Outcome, as the agent reported it.** Both questions reached their documented outcome in
about 6 minutes, including a 1 min 32 s build. The automatic `delivery-date` question came
back `answered`. The `invoice-status` question was `pending` until the owner decided, and
then returned his decision; asking for its answer again returned `unknown-handle`, as
documented (an answer is returned once). The agent read no code, tests or scripts.

**Path taken.** `/llms.txt` listed "Quickstart for an AI agent" under Get started; the
agent followed it, the quickstart it builds on, and the CLI reference's section on driving
the program from an agent. It checked the runtime directory as the walkthrough says and put
the endpoint there (a 43-byte socket path; in its scratch directory it would have been 117
bytes).

**Run 1 against run 2.**

| | Run 1 | Run 2 |
|---|---|---|
| Both documented outcomes | Yes | Yes |
| Workarounds the docs did not describe | One (the socket path limit) | None |
| Owners set up again | One | None |
| Code, tests or scripts read | None | None |
| Start-here page for an agent requester | None | Quickstart for an AI agent |
| Time | About 13 minutes | About 6 minutes |

**Findings.**

| # | Finding | Effect | Fix |
|---|---|---|---|
| J1 | After `quit`, the socket is removed but its directory stays, empty; the docs did not say so. | Cleanup by hand. | The CLI reference and the walkthrough say so, and to remove it when done. |
| J2 | The walkthrough called the grant's purpose "never sent", but the agent's grant listing includes it (as the specification says). | Possible surprise for an owner. | The walkthrough says it is shown to the owner and in the agent's grant listing, never sent to the peer. |
| J3 | Long JSON lines (the invite, the acceptance) wrap in a terminal multiplexer's window. | About a minute. | None needed: `pair` now has `--json` and `--non-interactive` (#82), so an agent can take them from standard output. |
| J4 | Port 8008 was taken on the machine. | None: the documented message and `--port`. | Already documented. |

The agent also noted that the question's `expiresAt` matched the grant's end, which was
the earlier of the two limits the specification gives; nothing to change.

**Entry point.** `/llms.txt` → "Quickstart for an AI agent": a single start-here path for
an agent requester, which run 1 lacked.
