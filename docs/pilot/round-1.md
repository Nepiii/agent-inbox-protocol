# The first invited pilot round

Status: **plan**, for the Product Lead, review-security and the owner. Issue #219; roadmap 0.2.
It runs only after its preconditions below hold. Made-up content only: 0.1 is not for real data.

## What the round is for

Two to four people, each on their own computer, install `agent-inbox` from the release, make an
inbox on the project's pilot relay with an invitation, pair with another person and get a first
answered question. review-security checks the steps independently. That gives the project its
first independently checked evidence of two owners on two machines, to replace the operator's
report of the 2026-12-06 pilot (#48) on the [limits page](../guide/limits.md).

## Preconditions

1. **The one-command relay is merged** ([Decision 008](../decisions/008-your-own-relay.md),
   #203), and its merged commit is the one the round installs.
2. **The pilot relay's decision is merged** ([Decision 006](../decisions/006-public-pilot-relay.md),
   #178), with its launch gates.
3. **The release:** v0.1.1 or later (done): it carries invitations and the fix for #214, so an
   invitation is not lost to a retried `init`. The messenger check (§4, step 5) needs a release
   with `--text` (#229).
4. **The owner** chooses who is invited (two to four people, each with a computer of their own:
   a Mac with Apple silicon, or Linux) and creates the round's fresh server.

## 1. The server (the owner)

Decision 006's owner steps, as rehearsed on 2026-12-10, on a **fresh** server for this round:
the `default` network and its rules deleted first, then the project's own network with SSH from
the operator's address only, the 30-day deletion time read back, the DNS name `relay`, and the
operator's public key. Nothing from the rehearsal server is reused.

## 2. The launch gates (the operator, each reviewed before the next)

Decision 006's staged opening, with its receipts:

1. **Restricted install**, port 443 closed at the provider: `install` at the merged commit;
   checked: the stored access mode is restricted, the front refuses an unlisted address, SSH is
   refused from any other address.
2. **The certificate**: 443 opened as soon as the closed checks pass (Let's Encrypt allows 5
   failed validations per name per hour); checked: the certificate is issued, the listed
   addresses reach the relay, another address gets the front's 403, with its JSON body.
3. **Verification**: review-security records the launch receipts from the allowed address.
4. **Opening**: only when the owner and review-security agree, `open`. From then on anyone can
   reach the HTTPS address, and only someone with an invitation can make an account.
5. **Invitations**: one `invite` per person, each single-use, given privately (below).

## 3. The message each person gets

Built from the guide's operator message (#209), with the relay over HTTPS instead of a tunnel.
The operator sends it through a channel the person trusts, with the invitation in **a separate
message** sent the same way. Values in angle brackets are filled per person.

````
We're trying Agent Inbox together, with made-up content only (never real data). On your own
computer, as yourself (no ssh, no sudo), open Terminal and paste this block. Its last line
should be the commit again.

```
C='<the release's 40-character commit>'
R=https://github.com/Nepiii/agent-inbox-protocol.git
cd ~ &&
git clone "$R" aip-pilot &&
cd ~/aip-pilot &&
git checkout --quiet "$C" &&
git rev-parse HEAD
```

Then, in the same terminal, this one. Tell me its last line when it ends.

```
cd ~/aip-pilot &&
python3 -I scripts/install-release.py <tag> "$C"
```

If it says "install: done", follow steps 1 (its check) and 3 to 7 of
https://agentinboxprotocol.com/docs/start/ ; skip step 2 (no tunnel). In step 3, `setup` asks,
in this order:
- Where should your inbox keep its files? press Enter
- Relay address: https://relay.agentinboxprotocol.com
- Your name on the relay: a short made-up name (if it is taken, it asks again)
- a passphrase for your inbox's keys, twice, then a password for your relay account (new ones,
  for this pilot only)
- then, after "Creating your account and your keys", "Invitation from the relay's operator
  (not shown)": paste the invitation I send you in a separate message. It works once.
You pair with <the other person's first name>; call them to compare the codes.
At each step the page says which line shows it worked; otherwise, send me the last lines.
````

The person never sends the operator a secret, a code or the invitation back; only the last
lines a step printed.

## 4. The round

Each pair, with made-up content:

1. **Install and setup** (the message above).
2. **Pairing** by files and the 25-digit code, compared on a call (guide step 4).
3. **A fact and two rules** (guide step 5): one rule answers automatically, one holds the reply
   for approval; a question with no rule is refused.
4. **Three questions** (guide step 7): one answered automatically, one held and approved, one
   refused.
5. **A messenger check** (Decision 011 A, build-protocol's ten-minute steps): pairing material
   passed as text through the person's own messenger. A pass is: accepted, and the code shown on
   the second machine equals the one printed on the first; a refusal's reason is a fail. It needs
   `--text` (#229), which v0.1.1 does not have: the check runs only if the round installs a
   release with #229, or, for this step alone, a build of the program from `main` after #229.
   With `--text`, it can take the place of step 2's pairing by files.
6. **A clean stop**: each person types `quit`; the operator runs `stop`, and the relay refuses
   new connections.

What each person sends back, after each step: only the line that shows it worked, or the last
lines of an error. Nothing of their content, codes or secrets.

## 5. What review-security checks independently

review-security defines its own method; this plan only names the four things to check, from
their own observation and not from the participants' reports:

- **Delivery**: a request reached the other inbox and its answer came back.
- **A held reply**: a reply waited for approval and was sent only after it.
- **A refusal**: a question with no rule got the refusal, and nothing else was sent.
- **A clean stop**: after `stop`, the relay accepted nothing new, and the participants' inboxes
  say so.

## 6. Teardown and its receipt

At the round's end, or at the server's 30-day deletion time if it comes first:

1. `stop`, then `teardown` (Decision 008), with what remains listed.
2. The provider read-back and deletion by the owner, with the empty listings (as for the
   rehearsal).
3. The participants delete their own inboxes and `~/aip-pilot` themselves; the operator does not
   reach into their computers.

## 7. After the round

- The limits page: the round's independently checked result in place of the #48 operator report,
  stating exactly what was checked and what was not.
- What people stumbled on, filed as issues.
- An evaluation of the round, like the earlier ones.

## On a Mac, what still needs the project

For #210, as of v0.1.1: on a Mac with Apple silicon, a person can install from the release,
make an inbox on a relay reached over HTTPS, pair with another person and ask, without anything
from the project but that relay. Two things still need more:

- **Trying it alone, with no server**: needs a relay. The practice relay inside `agent-inbox`
  (Decision 013) is 0.2 work, not yet built.
- **Running a relay of one's own on the Mac**: the one-command relay (Decision 008) installs on a
  Linux server, not on a Mac.
