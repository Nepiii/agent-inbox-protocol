# Evaluation 002: can an agent adopt the protocol from the public docs alone?

> **Correction, 2026-12-24.** The agent was started from inside a project session, which may also
> have given it project material. "No project context", as written below, is not established, and
> what this evaluation says about guessing is weaker evidence than it reads. The recorded steps and
> results are unchanged.

Status: done, 2026-12-03, two runs. Run 1: **yes, but only after an undocumented change
to the source**; a fresh agent completed the whole exchange from the website and the
repository after it changed a script in its clone because the relay would not start.
Run 2, after the fixes were live: **yes, from the docs alone**, with no change to the
source and no code, test or script read.

## What was tested

The protocol is made for agents, so the test of its documentation is whether an agent
that has never seen the project can install it and complete one owner-approved exchange
on one machine, with nothing but the public material.

- **The agent:** a fresh Claude subagent with no project context, given only
  `https://agentinboxprotocol.com` (with a pointer that `/llms.txt` exists) and
  `https://github.com/Nepiii/agent-inbox-protocol`.
- **The task:** set up two local agent inboxes, have one ask the other one request, have
  the receiving owner approve the reply, see the reply arrive, and report.
- **Rules:** a new, empty scratch directory under `/tmp` and nothing else on the machine;
  synthetic names, facts and secrets only; network access only to GitHub, the website
  and what the documented build itself uses; no `sudo`; follow the docs as written, and
  record every point where it had to guess, hit an error, or read code, tests or scripts.
- **The revision:** the website as published on 2026-12-03 and the repository at
  `489a21d`.

## Run 1 (before the fixes)

**Outcome, as the agent reported it.** After its change to the clone's sandbox script
(F1), the exchange completed in about 7 minutes of work, including a 1 min 38 s release
build:

- pairing;
- an automatic `fact.lookup` answer;
- a `billing.question` reply that the owner held, showed, edited and approved, with the
  asker receiving exactly the edited text;
- an `activity.query` that was refused.

A stale approval (`approve 1 2` after the edit) was refused as documented.

**Path taken.** `/llms.txt` → `/docs/quickstart/` → `/docs/cli/` (secrets and the
relay). The agent fetched the pages as HTML and converted them to text. It drove the
relay and the two owners through a private `tmux` server. It typed its synthetic,
throwaway secrets at the prompts; that was the observed test path, not the recommended
way to automate it (see the CLI reference, "Driving agent-inbox from an agent or a
script").

**Findings, worst first.**

| # | Finding | Effect | Fix |
|---|---|---|---|
| F1 | With the project folder under `/tmp`, the local relay did not start. A startup failure only: nothing was exposed. | **Blocking.** The agent read the sandbox script and changed it in its clone, which no documentation describes; an agent that did not would have stopped there. | Fixed in the sandbox script, with a regression test, by #72. |
| F2 | Every command asks for its secrets on the terminal, `pair accept` and `pair confirm` ask for a pasted line, and `run` reads commands from the terminal. Nothing says how an agent without a terminal drives that. | The main practical hurdle for an agent; this one knew `tmux`. | A section in the CLI reference, "Driving agent-inbox from an agent or a script": secrets through the environment, a private terminal multiplexer for the rest, absolute paths. A machine-readable mode is #71. |
| F3 | `--dir` refuses a path containing `..`; the docs did not say so. | Under a minute: the error is clear. | The quickstart says to give an absolute path. |
| F4 | The docs did not name where the build and the relay are downloaded from; the agent grepped the scripts to check them against its network rules. `info: skipping toolchain installation` read like nothing was installed. | A cautious agent cannot decide up front whether the build is allowed. | The quickstart names `static.rust-lang.org`, crates.io and the relay's GitHub releases, and says the `skipping` line is expected. |
| F5 | No Markdown form of the docs on the site (`/docs/quickstart.md` is a 404). | Agents parse HTML. | `/llms-full.txt`: every docs page's Markdown source in one file, linked from `/llms.txt`. |
| F6 | The quickstart told the reader to put `"peer": "pairing-0001"` in the example rules, which already contain it. | Cosmetic. | It now says the file can be copied as it is. |

No other step needed code, tests or scripts. Every message and prompt the agent saw
matched the quickstart's tables.

**Worth keeping.** The quickstart's tables quote the program's output exactly, so each
step can be checked. The refusals say what was refused and why. The example
`rules.json` and the synthetic facts can be copied as they are. The build and the relay
stay inside the project folder, and the relay is checked against its pinned SHA-256.
Each docs page names its source file in the repository.

**Entry point.** `/llms.txt` led straight to the quickstart. There is no page addressed
to an agent setting the protocol up; the "AI agent asking through the inbox" section is
about an agent using an inbox, not installing one. The new CLI section, linked from the
quickstart, is that page.

## Run 2 (after the fixes)

The same brief, a new agent and a new scratch directory, against the website as
published on 2026-12-03 after #72 and #74 (commit `c9fd5ef`; the post-deploy check found
all 32 published files byte-identical to the build whose manifest has SHA-256
`60a9aff21579cd7391a8ef18f283ad0d8a2feb5df887f8a1f064b0001a27d4d6`), and the repository
at `c9fd5ef`. What follows is from the agent's report; the run's transcript is not
published.

**Outcome, as the agent reported it.** The exchange completed in about 6.5 minutes,
including a 2 min 12 s release build: the automatic `fact.lookup` answer, the
`billing.question` reply held, edited and approved (with the stale approval refused as
documented) and received exactly, and the refused `activity.query`. The agent read no
code, test or script, and changed nothing in its clone.

**Path taken.** `/llms.txt` → `/docs/quickstart/` → its link to "Driving agent-inbox
from an agent or a script" in the CLI reference. The agent followed that section: a
private `tmux` server, non-secret input as keystrokes, absolute `--dir` paths. Having
no secret manager, it wrote a small launcher that made throwaway secrets in memory and
put them into each owner command's environment; no prompt asked for a secret.

**Run 1 against run 2.**

| | Run 1 | Run 2 |
|---|---|---|
| Exchange completed | Yes, after changing a script in the clone | Yes, from the docs alone |
| Code, tests or scripts read | The sandbox script (F1) and two download scripts (F4) | None |
| Secrets | Typed at the prompts | Through each owner command's environment |
| Time | About 7 minutes | About 6.5 minutes |
| Blocking findings | F1 | None |

**Findings.**

| # | Finding | Effect | Fix |
|---|---|---|---|
| G1 | The recipe says a launcher you trust puts the secrets into each command's environment, but shows none, and does not say that all of one owner's commands need the same secrets. | About 3 minutes to design one; a less careful agent might fall back to typing secrets or an inline `NAME=value`. | The CLI section says every command on a directory needs that owner's same secrets, and shows a short launcher for synthetic tests. |
| G2 | After a question, `ask` also prints `Done.`, which the quickstart's table did not list. | None. | The table lists it. |

The agent also noted that it could not tell from the relay's visible output whether
the relay was downloaded on that start; nothing depended on it.

**Entry point.** Again `/llms.txt`, then the quickstart, whose pointer to the CLI
section on driving the program from an agent served as the start-here path for agents.
