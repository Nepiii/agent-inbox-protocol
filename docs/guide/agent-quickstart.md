# Quickstart: an AI agent asking through the inbox

This continues the [quickstart](quickstart.md): alice's AI agent asks bob's inbox through
alice's, and bob approves each reply, over the MCP bridge, on one machine. The bridge gives the agent none of
alice's store, rules or secrets: it asks only what alice's **grants** allow, with
**templates** alice wrote, and gets each answer once, marked untrusted. The contract is
[the agent requester specification](../spec/v0.1/agent-requester.md); this is its
configuration C. **Synthetic data only, and no isolation:** the agent runs as alice, so
it could still read everything she can, her store included, directly.

These steps are the one-machine walkthrough, on Linux: the local relay runs on Linux only.
For the agent's endpoint on a Mac, see [On a Mac](#on-a-mac) at the end.

## 1. Two inboxes, one asking through its agent

Make two inboxes and pair them, as in the [quickstart](quickstart.md): one answers (it
allows the other, with a fact, as in steps 4 to 6 of
[your inbox, step by step](start.md)), and the other's AI agent asks.

## 2. Templates, the agent endpoint, the connection, a grant

Follow "Connect your AI agent (optional)" in [your inbox, step by step](start.md): a template
with the inbox closed (`template add`), the inbox opened with its agent endpoint
(`run --agent`), `connect claude` in another window, and a grant typed in the open inbox
(`grant <contact> <minutes> <asks> <template>`).

## 3. What the agent sees

The agent asks once with `inbox_ask`, which gives it a handle, and reads the result with
`inbox_answer` on that handle. While it says `pending`, it reads the same handle again later;
it never asks a second question for this. The final status is returned once: after that the
handle is unknown.

| The answering inbox | `inbox_answer` |
|---|---|
| `* A reply is waiting for you. Type:  review`, until its owner decides in `review` | `pending` |
| The owner types `y` in `review` | `answered`, with exactly the statements shown, marked `"untrusted": true` |
| The owner types `n` in `review` | `refused` |

The owner decides on the reply exactly as `review` shows it: the question first, as the other
person's words, not instructions, then the exact reply. Nothing is released unless the owner
says so. The asking inbox's window shows one line per question asked, with the contact, the
template and the grant's purpose, and one per answer handed over, with the contact. Neither
line shows the question or the answer.

To stop: type `quit` in both inboxes (grants, handles and the socket end with the asking
inbox), then stop the relay. The agent's tools then answer `inbox-unavailable`.

The rules behind each step, and what is not protected, are in
[the command reference](../cli.md#an-ai-agent-asking-through-the-inbox).

## On a Mac

On macOS on Apple silicon, `run --agent-endpoint` and the bridge work as described here.
They are tested in CI there, with the relay leg in memory; the program is built for
macOS 14.0 and later. The same limits apply: synthetic data only, and no isolation.

This walkthrough is not a Mac setup. The local relay runs on Linux only, and an agent on
a Mac meeting a peer through a real relay is not shown yet (#48). In the accepted
[two-machine setup](../two-machines.md), the Mac reaches the Linux machine's relay
through a loopback SSH tunnel. That is how a Mac owner reaches a relay. It is not a
tested setup for an agent on the Mac, and never a reason to expose the relay beyond the
loopback.

For the endpoint directory on a Mac:

- `$XDG_RUNTIME_DIR` is usually not set. `$TMPDIR` goes through the `/var` link, and the
  endpoint refuses a path through a link. Use its real path.
- The endpoint directory itself must be yours and private (mode 700). `run` makes it
  that way when it creates it.
- The directories above it follow the rule in the
  [command reference](../cli.md#an-ai-agent-asking-through-the-inbox): yours or root's,
  and not writable by group or others (sticky directories such as `/tmp` are accepted).
  The suggested path below passes these checks: CI on macOS serves an endpoint under
  `$TMPDIR`'s real path.
- On a Mac, no directory in the path may have an access-control entry that allows
  anything. Entries that only deny are fine, such as a home directory's.
- Inspect, read-only. If a directory fails, choose a new, dedicated short directory under
  directories that pass. Don't change an existing directory's access-control list.

This checks the existing directories above a new endpoint directory, `/` included:

```
ep="$(realpath "$TMPDIR")/agent-inbox-alice"   # /private/var/folders/…; run makes it
printf '%s' "$ep/inbox.sock" | wc -c          # at most 103
d="$(dirname "$ep")"; while :; do ls -led "$d"; [ "$d" = / ] && break; d="$(dirname "$d")"; done
```
