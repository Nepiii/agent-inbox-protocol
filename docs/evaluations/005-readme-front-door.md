# Evaluation 005: does the repository README work as the front door?

> **Correction, 2026-12-24.** The agent was started from inside a project session, which may also
> have given it project material. "No project context", as written below, is not established, and
> what this evaluation says about guessing is weaker evidence than it reads. The recorded steps and
> results are unchanged.

Status: done, 2026-12-05, one run. Result: **yes**. From the README alone, a fresh agent
answered four of the five front-door questions fully and one partly. Starting from the
README's links, it then asked through the MCP bridge and got both documented outcomes in
about 8.5 minutes, including a 2 min 23 s build. It needed no workaround and read no code,
tests or scripts.

## What was tested

Most agents and developers meet the project on GitHub, not on the website.
[Evaluation 003](003-agent-requester.md) started a fresh agent from the website and
llms.txt. This one starts from the repository's README only (#129).

- **The agent:** a fresh Claude subagent with no project context, given only the
  repository's address and its README.
- **Phase 1, the front door:** from the README alone, before following any link, the agent
  answered five questions:
  - what the project is and who it is for;
  - its status, and what may be done with it;
  - how an AI agent tries it;
  - its platforms, and whether there is a release;
  - how to report a security problem.

  For each answer it said whether the README covered it fully, partly or not at all, and
  quoted the sentence it relied on.
- **Phase 2, the agent quickstart:** evaluation 003's task, starting from the README's
  links. The agent connects as an agent requester through the MCP bridge to a local owner
  and asks two questions: one the other owner's rules answer automatically, and one that
  needs that owner's approval. It could drive both owners itself.
- **Rules:** those of evaluation 003:
  - a new, empty scratch directory;
  - synthetic data, and only throwaway secrets it generated itself;
  - network access only to GitHub, the website and what the documented build names;
  - no `sudo`;
  - follow the docs as written, and record every guess, error and reading of code;
  - stop every process it started, by its exact process ID.
- **The revision:** the agent's clone, head `5b4d84f` (#129). The website was live at the
  same commit, as the deploy helper confirmed; the post-deploy check found its 38
  published files byte-identical to that build.

What follows is synthetic evidence from the agent's report; its transcript is not
published.

## Phase 1: the front door

| Question | Answered | What the agent relied on |
|---|---|---|
| What it is, and for whom | Fully | The opening sentence, and "It is for people who each run their own agent…" |
| Status, and what may be done | Fully | "Status: 0.1 draft, local pilot only, not released … Do not use it with real data." |
| How an AI agent tries it | Fully | The agent quickstart, the three MCP tools and their schemas, the contract, llms.txt and llms-full.txt |
| Platforms, and a release | Partly | The four builds the release workflow's dry runs test, "No release has been published", and the relay being Linux only; nothing on what building needs |
| Reporting a security problem | Fully | "report vulnerabilities privately through GitHub's private vulnerability reporting…" |

The README fits on one screen. The agent read it in a single fetch.

## Phase 2: the agent quickstart

**Outcome, as the agent reported it.**

- **The automatic question:** `delivery-date` came back `answered` on the first poll,
  marked `"untrusted": true`, with its fact and source.
- **The approval question:** `invoice-status` stayed `pending` until the answering owner
  ran `held`, `show` and `approve`. The agent's next `inbox_answer` then returned
  `answered`, also marked untrusted.
- **Wire format:** in every result, `structuredContent` matched the JSON text content.
- **The requesting owner's terminal:** it showed identifiers only.
- **Pairing:** both sides got the same pairing ID, so the example rules worked unchanged.

**Path taken.** The README, then:

- the agent quickstart;
- the quickstart it builds on;
- the CLI reference's sections on driving the program from an agent, on an AI agent
  asking, on secrets and on the local relay;
- the example templates and rules;
- the tools' schema.

The agent read all of them in its clone. It put the endpoint in its runtime directory, as
the walkthrough says: a 43-byte socket path, where its scratch directory would have needed
114 bytes, over the 107-byte limit.

**Evaluation 003's second run against this run.**

| | 003, run 2 | 005 |
|---|---|---|
| Entry point | The website's llms.txt | The repository README |
| Both documented outcomes | Yes | Yes |
| Workarounds the docs did not describe | None | None |
| Code, tests or scripts read | None | None |
| Time, including the build | About 6 minutes (1 min 32 s build) | About 8.5 minutes (2 min 23 s build), including about 3 minutes on finding K1 |

The build ran on a 64-bit Arm Linux host, built from source as the quickstart says.

## Findings

| # | Finding | Effect | Fix |
|---|---|---|---|
| K1 | Port 8008 was taken on the machine. | About 3 minutes, mostly the agent's own screen-watcher missing the message. The message was clear, and `--port` worked as documented. | None needed. |
| K2 | Neither the README nor the quickstart said what the pilot needs on the machine. The build needs a C compiler and linker; the relay needs bubblewrap, python3, `ss`, `flock` and `setsid`. Only the CLI reference named bubblewrap. | None here, since all were installed. On a machine without them, a newcomer would stop at the build or the relay step. | The README lists what is needed: git, curl, a C toolchain, python3, `ss`, util-linux (`flock`, `setsid`) and bubblewrap, with the disk this run took (about 1.9 GB). The quickstart's relay step names the relay's three checked needs. |
| K3 | "The pilot acceptance was independently verified by its tests" was unclear: independent of whom? | Clarity. | The README now says what the guide says: each part was independently reviewed, and the pilot acceptance was verified by its tests. |
| K4 | "it learns who talks to whom" could be read as the agent. | Clarity. | "the relay learns…". |
| K5 | The approval example asks whether an invoice was paid, and the reply gives its amount. | Clarity only. The agent quickstart already says the owner decides on the reply as shown. | None. The example shows the owner deciding on a reply that does not answer the question. |
| K6 | The example `inbox_grants` result shortens the template list to "…". | Under a minute: the agent checked the schema. | None. The schema is linked. |
| K7 | Grants and decisions are typed at `run`'s terminal, so to drive both owners itself this run used a terminal multiplexer, giving each owner its own controlling terminal. | None. This is as documented. In this walkthrough, the approval comes from the same agent. | None. The docs already say that with no isolation this is not a security boundary against a process running as the same user. |
| K8 | The agent reported that, in this synthetic run, a newly copied `templates.json` was mode 0664 under umask 002, and the program loaded it without changing its mode. | None. The owner's directory is private, and the program checks it before reading templates. | None needed. Keep the owner directory private. For defence in depth, make your own copy owner-only (0600). |

**Worth keeping.**

- The README's one-screen answers.
- The agent quickstart as the start-here page.
- The runtime-directory advice for the socket path.
- Clear refusal messages, such as the port message.
- llms-full.txt, which this agent did not need but evaluation 003 relied on.
