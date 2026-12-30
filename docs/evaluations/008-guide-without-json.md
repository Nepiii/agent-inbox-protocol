# Evaluation 008: a first answered question, without editing a file?

> **Correction, 2026-12-24.** The agent was started from inside a project session, which may also
> have given it project material. "No project context", as written below, is not established, and
> what this evaluation says about guessing is weaker evidence than it reads. The recorded steps and
> results are unchanged.

Status: done, 2026-12-10, one run. Result: **yes, from an empty home folder to an answered
question in about four minutes, with no retry and no file edited.** A fresh agent acting as a
non-expert followed only [Your inbox, step by step](../guide/start.md), steps 3 to 7. It
played both people, as the page's "Trying it alone first" describes. The second inbox asked
"When is the seed order due?" and got: "The seed order is due on 2030-03-01.", with its
source label, project and date, after the first inbox's owner approved that exact reply. One
point could lead a person off the page: after pairing, the program prints the lines that
start the inbox, while the page first adds a fact and a rule (step 5).

## What was tested

Decision 007 added `fact add`, `rule add` and `template add`. Each writes the owner's file by
asking one question at a time, so that a person never edits JSON (#188, #190). #192 rewrote
the guide around them:
- new step 5: a fact and a rule;
- step 6: starting the inbox, checked by the loaded-counts line;
- new step 7: a first question, its approval and its answer;
- step 8: `template add` before the agent's grant.

This run tested steps 3 to 7 at #192's first head, `ade551e`, on main `1ac2da1`.

- **The person:** a fresh Claude subagent with no project context. It was told to act as someone
  who uses a terminal when told what to type and follows written instructions literally. It
  read only the page, and was told to record every guess, retry and difference from the page.
  It read no other file and followed no link.
- **The environment, set up in advance:**
  - The program was built at `1ac2da1` and placed where step 1's `export PATH=` line finds it.
  - A local relay answered at `http://127.0.0.1:8008`, the address `setup` suggests, so
    step 2's tunnel was not needed.
  - The home folder was empty apart from the program.
- **The terminals:** real terminals of the agent's own private terminal multiplexer server,
  typed into and read from the screen, one question at a time.
- **Synthetic only:** the names `ana` and `bob`, throwaway secrets, the page's example fact
  and rule, and a throwaway local relay. All of it was deleted afterwards.

**Not tested:** step 1 (the build), step 2 (the tunnel), two people on two machines, a Mac,
and step 8 (the agent). The guide's step 8 wording comes from a real session by the author at
the same commit, not from this run.

## What happened

| Step | What the person saw |
|---|---|
| 3, twice | `A relay answered.`, `Again, to check:`, then `setup: done, inbox at …/agent-inbox` (and `…/agent-inbox-2`), with `Its rules.json and facts.json start empty: until you add rules, every request is refused.` |
| 4 | `pair: invite written to …`; on accept, the code and `Same digits? [y/N]` **before** the passphrase and password; `pair: accepted the invite of @ana:relay.test as pairing-0001 (code matched)`; then `pair: paired with @bob:relay.test as pairing-0001 (code matched)`. After accept and confirm: `Next, open a second terminal, keep it open, and run there: … agent-inbox --dir . run` |
| 5 | Every `fact add` and `rule add` question in the page's order; `Fact 1 written.` and `Rule 1 written.`. The rule's peer showed as `awaiting-room` for the inviter and `active` for the accepter. |
| 6 | `agent-inbox is running. 1 rule(s), 1 fact(s) loaded, 0 fact record(s) rejected.` in both; `status` showed `pairing-0001 … active`. |
| 7 | `Done.` and `Asked as req-…`; on the other side `* A reply is waiting for your review. Type: held`, then `held`, and `show 1` with the question as untrusted data and the reply with its source; `approve 1`, `y`, `Recorded.` and `sent.`; then the asker's `* Reply to req-… from pairing-0001: answer` with the fact and `source order email, project garden-app, recorded 2029-12-01T00:00:00Z`. |

The author checked the last screen of both inboxes before deleting the setup: it was as the
person reported.

## Findings, and where each went

**The page** (fixed in #192):
1. **The pairing commands point to `run` before step 5.** Someone who follows the screen starts
   their inbox with `0 rule(s), 0 fact(s)`, then has to `quit`. Step 4 also said accept prints
   "the next lines to run". Step 4 now says to leave those lines until step 5 is done.
2. Practising alone did not say which terminals to use. It now says: one command terminal per
   inbox, and one `run` terminal each, four in all.
3. "Right after pairing … it shows `awaiting-room`" holds for the one who invited only; the one
   who accepted sees `active` at once. The page now says so.
4. The page said each `pair` command asks for the secrets "like `setup`"; accept and confirm
   first ask to compare the code. The page now says so.
5. The practice inbox needs `~/agent-inbox-2` in every `cd` line, `status` included. The page
   now says "every `cd` line".

**The program** (to build-protocol, Decision 007's owner):
6. After `pair accept` and `pair confirm`, the "Next" lines could name `fact add` and `rule add`
   before `run`, so that the screen and the page agree. Done in #195: they now do, and step 4
   of the page quotes them.

## Still to show

- Step 8 by a fresh person: `template add`, `run --agent`, a grant, and an agent asking through
  a real model.
- The same steps on a Mac, and between two people on two machines through the tunnel (the
  pilot after the release).
