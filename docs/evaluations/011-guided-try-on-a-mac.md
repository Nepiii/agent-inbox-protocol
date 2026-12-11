# Evaluation 011: the guide's first steps on a Mac, by a person, with help

Status: done, 2026-12-10 and 2026-12-11. Result: **on a Mac with Apple silicon, the program
built, the tunnel connected on the first try and `setup` made an inbox through it, but only
once the person was walked through one pasted block at a time in chat.** Given the guide's link
and a list of values, the person did not know what to do first, and ran nothing. This is a
lead-guided run, not a person following the page alone. It led to #209 (the operator's
message, the alone path first, and "on your own computer, as yourself") and to the first
pilot round's message (#233).

## What was tried

- **The person:** the project's owner, on their own Mac with Apple silicon, someone who uses a
  terminal when told what to type. Made-up names and content only.
- **The page:** [Your inbox, step by step](../guide/start.md) at `baf17af` (before v0.1.0),
  steps 1 to 3: build the program, start the tunnel to the project's pilot relay, run `setup`.
- **The help:** the Product Lead, in chat. First a message with the page's link and the values
  for steps 1 and 2; then, when that did not work, one block of commands per step, pasted in
  chat, each ending with a line to report back.

**Not tested:** steps 4 to 8 (pairing, rules, questions, connecting an agent); a person
following the page alone; two people.

## What happened

| Step | What the person saw |
|---|---|
| The first message | The guide's link, project news, the values for two different steps, an optional step and a request to take notes. The person replied that they did not understand what to do, and ran nothing. |
| 1. The program | Walked through in one pasted block: the clone stopped because a `~/aip-pilot` from an earlier pilot already existed (not a git repository); it was renamed, nothing deleted, and the block run again. From the clone to the built program took under three minutes. Before running it, the person asked whether to run it as root on the relay machine. |
| 2. The tunnel | `scripts/relay-tunnel.py` connected on the first try, over the person's existing route to the relay machine: its first run on a Mac. |
| 3. Your inbox | `setup` made the inbox in the home folder, with the account registered through the tunnel. |

The person did not open the page during the run: everything went through pastes in chat.

**Installing from the release, later:** the same person installed each release on the same Mac
with `scripts/install-release.py`, with the GitHub CLI signed in:
- v0.1.0 (2026-12-10): it ran to its end and the program answered `Usage: agent-inbox setup`;
  the attestation stage's own lines were not kept.
- v0.1.1 (2026-12-11): the attestation check passed (`it was built by the release workflow at
  v0.1.1, from 8bfcb3cf…`) and the program answered the same. The earlier install's `~/aip`
  was moved aside first, as the script refuses a destination that exists.

## Findings, and where each went

1. **A list of values and a link is not a first action.** The person needs one thing to do now,
   and what they will see when it worked. → #209: the guide's ready-made operator message: one
   line of purpose, then step 1's own blocks, then the tunnel's values in the order and words
   it asks for them.
2. **The operator's own message drifted from the page** (it named the agent step by an old
   number). → #209: the message is copied from the page, and a test keeps its blocks identical
   to step 1's.
3. **Where to run it was not obvious:** "as root, on the relay machine?" → #209: step 1 and the
   message say "on your own computer, in its Terminal, as yourself: no `ssh`, no `sudo`".
4. **A folder from an earlier pilot stopped the clone.** → The first pilot round's message
   (#233) checks first that its three folders do not exist, and stops for the operator if one
   does, moving nothing.
5. **The alone path came last on the page, though it changes how every step is done.** → #209:
   "Trying it alone first" moved to the top, with its three success lines.
6. **One block per step, ending with a line to report, worked where the page's small blocks
   and prose in between did not.** → #209's operator message, and #233's.
7. **On a Mac, trying it alone still needs a relay and a tunnel.** → #210, Decision 013: a
   practice relay inside `agent-inbox`, for 0.2.

Not acted on: the page is in English only, and the person wrote in French.

## Still to show

- A person following the page alone, with the operator's message, through step 7.
- Two people, each on their own computer: the first pilot round (#219).
