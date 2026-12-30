# Evaluation 006: can a person follow "Your inbox, step by step"?

> **Correction, 2026-12-24.** The agent was started from inside a project session, which may also
> have given it project material. "No project context", as written below, is not established, and
> what this evaluation says about guessing is weaker evidence than it reads. The recorded steps and
> results are unchanged.

Status: done for steps 3 to 5, 2026-12-07, one run. Result: **yes, for those steps**. A fresh
agent acting as a non-expert person followed [the guide](../guide/start.md) on its own and
used nothing else. It set up two inboxes, paired them by files with their codes compared, and
started both until `status` showed the pairing `active`, in about 5 minutes. Every command
worked the first time, every success line the page quotes appeared, and nothing had to be
retried.

**Not shown here:** steps 1 (the build) and 2 (the tunnel). They need a Mac and real SSH
access to the relay machine; a person's first try on their own Mac is their first test
(below).

## What was tested

Decision 002 ([#151](https://github.com/Nepiii/agent-inbox-protocol/pull/151)) set the goal: a person sets up their inbox
and pairs with someone without hand-edited configuration, long pastes or placeholders, and
knows at each step what success looks like. The #48 pilot had failed that on its SSH
configuration, pasted JSON and a typed `<revision>` placeholder. The CLI half
(`setup`, pairing by files, `status`) came in #152 to #155. This evaluation tests the guide
written on top of it.

- **The person:** a fresh Claude subagent with no project context. It was told to act as
  someone who uses a terminal when told what to type, to follow only the page, and to record
  every edit, guess, retry and unclear point.
- **The program:** #155's build (`884a950`), the first with `setup`.
- **The terminals:** the agent typed into real terminals of its own private terminal
  multiplexer server, and read their screens. Its home folder was a new, empty one.
- **Synthetic only:** made-up names, and secrets it invented and typed at the hidden prompts.

**Deviations, set by the environment and not by the page:**
- The program was built and placed on the path in advance. Step 1 was reduced to its final
  check, `agent-inbox --help`.
- No tunnel: a pilot relay answered on `127.0.0.1:8008` of the same machine, as the tunnel
  would make it answer. Step 2 was read, not run.
- One person with two inboxes, as the page's "Trying it alone first" describes. So the code
  was compared between two terminals, not read on a call, and the files were used where they
  were made, not from Downloads.

## What happened

| Step | Success line on the page | Seen |
|---|---|---|
| 1 (check only) | `Usage: agent-inbox setup` | yes |
| 3, `setup` (twice) | `setup: done, inbox at …` | yes, with `A relay answered.` along the way |
| 4, invite | `pair: invite written to …`, a code of 25 digits | yes, valid for 30 minutes |
| 4, accept | `pair: accepted the invite of … (code matched)` | yes, after comparing the code and answering `y` |
| 4, confirm | `pair: paired with … as pairing-0001 (code matched)` | yes |
| 5, `run` and `status` | `pairing-0001  @…  active` | yes, on both inboxes |

Each `setup` took about 30 seconds, each `pair` command about 20.

## Findings, and what changed in the page

None stopped the person. Each is a place where the page left them to guess:

1. **The `pair` commands ask for the secrets**, and the page did not say so. They call the
   passphrase "Store passphrase", where `setup` called it "Passphrase for your inbox's keys".
   The page now says so in step 4. The prompt wording went to the CLI's owner.
2. **In "Trying it alone", the second `setup` suggests inviting**, though that inbox accepts.
   The page now says to skip it.
3. **`cd ~/agent-inbox` assumed the suggested folder.** The page now says to use the `cd` line
   `setup` printed if another folder was chosen.
4. **The success lines' names show as `@name:relay…`**, with the pairing ID in the middle.
   The page now quotes them in that form.
5. **The `status` sample left out its first line.** That line is now in the sample.
6. **`awaiting-room` did not mean what the page said.** The page said it lasts until the
   *other* person starts; the person saw `active` once its own first inbox had started. In
   #155, right after pairing and before either inbox starts, `status` shows
   `awaiting-room`. `status` shows the pairing's state, not whether the other inbox is
   running. The page now says that.
7. **`quit` returns silently.** The page now says it returns to the prompt.
8. **Step 2's wording**, read only:
   - whether `user@address` counts as "the name you type after ssh";
   - what form the key takes;
   - "compare it with what the operator gave you, not with anything on the screen", which
     read as contradictory;
   - an unexplained exposure note.

   The page now gives an example for each route, says to paste the fingerprint from the
   operator's message, and puts the note plainly.
9. **`--help` is long**, and its first line can scroll away in a small window. The check is now
   `agent-inbox --help | head -1`.

The program's own wording was sent to the CLI's owner as suggestions, none blocking:
- one name for the passphrase;
- a next step that fits an inbox that accepts;
- a line when `run` stops;
- "their agent" in the pairing text.

## Still to show

- **Step 1 on a Mac:** Apple's command line tools, the project's Rust toolchain, and the
  build, with its real duration.
- **Step 2 with real SSH access:** `scripts/relay-tunnel.py`, its fingerprint check and its
  success line. Its own tests cover each refusal with synthetic hosts only.
- **Two people,** with the code read on a call.

The project owner's first try on his own Mac, alone with two inboxes, covers the first two;
its record will be added here.
