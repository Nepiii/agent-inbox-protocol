# Evaluation 002: can an agent adopt the protocol from the public docs alone?

Status: run 1 done, 2026-12-03; fixes in progress; run 2 pending, to be run once the
fixes are live. Result of run 1: **yes, but only after an undocumented change to the
source**. A fresh agent completed the whole exchange from the website and the
repository, after it changed a script in its clone because the relay would not start.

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

To be run once the fixes above are live, with the same brief, a new agent and a new
scratch directory, and recorded here against run 1.
