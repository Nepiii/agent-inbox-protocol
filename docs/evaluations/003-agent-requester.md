# Evaluation 003: can an AI agent ask through the MCP bridge from the public docs alone?

Status: run 1 done, 2026-12-04; fixes in progress; run 2 pending, to be run once the
fixes are live. Result of run 1: **yes, with one workaround the docs do not describe**.
A fresh agent connected itself as an agent requester through the MCP bridge and got both
documented outcomes. To do so it had to work around the socket path limit, and it set up
one owner twice.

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
| H1 | The endpoint's socket path may be at most 107 bytes, and the docs suggested no place for it. Inside the agent's deep working directory none fitted. `run` refused the path only after it had started and logged in, then exited. | About 6 minutes, plus H3. The agent built its own sandbox wrapper to shorten the path, which no doc describes; an agent without that skill would have stopped. | The docs say how to check a candidate directory (the runtime directory is often a good parent; the length; the ownership rule) and to choose another short directory of one's own otherwise. A follow-up on checking the path earlier is pending. |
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

To be run once the fixes above are live, with the same brief, a new agent and a new
scratch directory, and recorded here against run 1.
