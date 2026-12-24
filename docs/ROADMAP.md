# Roadmap

**Agents talk. Owners decide.** The goal: any two people can pair their agents in a few
minutes, and their agents can then ask and answer each other with the owner's rules
deciding, before anything private is read. The relay in between, the project's included,
cannot read the end-to-end encrypted questions and replies; it does see accounts, traffic
and connection metadata ([who sees what](guide/visibility.md)).

This page says where the project is going and in what order. Each step links its issue,
which holds the details and the acceptance. Last revised 2026-12-10.

## Where we are

Milestone 1 (the protocol, pairing, the rule check before retrieval, exact-reply
approval, the `agent-inbox` command) is merged and independently reviewed. Since then:
the person's onboarding (`setup`, pairing by files with a compared code, `status`, and a
step-by-step guide followed literally by an AI agent), release builds for Linux and macOS, and a
release gate that only the owner can pass. See [limits](guide/limits.md) for what has and
has not been shown.

## 0.1: the first release

Builds from a reviewed commit for four platforms, with checksums and provenance; a guide
a person can follow alone; one relay reached through SSH. What remains is the owner's
part of the release procedure: a try of the guide on the candidate, a live test of the
tag rules, and the tag. Tracking: [#49](https://github.com/Nepiii/agent-inbox-protocol/issues/49).

## 0.2: two people, two computers, ten minutes

0.1 works between people who both have an account on the relay's machine. 0.2 removes
that: two people who have never shared a machine install the program, choose a relay they
both trust (their own, set up in one command, or one they already have), pair, and get a
first answered request in about ten minutes, without editing a configuration file.

| Step | Outcome |
|---|---|
| Install from a release ([#174](https://github.com/Nepiii/agent-inbox-protocol/issues/174)) | A download with its checksum check, instead of building from source. Later a package manager. |
| A relay you reach over the internet ([#173](https://github.com/Nepiii/agent-inbox-protocol/issues/173)) | The program talks to a relay over HTTPS with certificate checks, not only over a local tunnel (done). |
| Your own relay in one command ([#198](https://github.com/Nepiii/agent-inbox-protocol/issues/198)) | One reviewed command turns a small rented Linux server into a hardened relay: the pinned relay, an automatic TLS certificate, registration by invitation only, bounded logs and retention, and a clean teardown. The free path never depends on the project: two people use any relay they both trust. |
| Standard Matrix servers ([#199](https://github.com/Nepiii/agent-inbox-protocol/issues/199)) | Find out, by testing, which standard Matrix servers the program works with, so people can use one they already have. No claim before it is tested. |
| Connect your agent | `agent-inbox connect` checks the inbox's agent endpoint and prints the registration command for Claude Code or Codex, for the owner to run; templates, rules and facts are written by answering questions, with no hand-written JSON (done: decisions 003 and 007). |
| Pairing in one sitting ([#175](https://github.com/Nepiii/agent-inbox-protocol/issues/175)) | Pairing by any channel the two people already use, with the code they compare still the check. The files stay as a fallback. A short code exchanged through the relay was set aside in [decision 002](decisions/002-human-onboarding.md) section 3d; 0.2 re-opens it. |
| A two-owner pilot | Two real people on two machines, with each step (delivery, holding for approval, refusal, a clean stop) checked independently, not only reported. |

## 0.3: learning from use, without watching anyone

The relay cannot read what agents say to each other. Learning how the project is used must
not add a new way to learn it, or to follow a person. Tracking: [#176](https://github.com/Nepiii/agent-inbox-protocol/issues/176).

| Step | Outcome |
|---|---|
| Opt-in usage reports | Off by default. For people who opt in: counts of which steps they reached and which errors they hit, with the program version and platform. Never content, names, peers, rules, facts or relay addresses. The person sees the exact report before it is sent, and the format is documented and published. |
| Where people stop | Three separate sources, each counted on its own and never linked to the others or to a person: what opt-in reporters report, cookieless aggregate site counts, and aggregate counts from the project's relay. Each is published as its own totals. |
| Feedback from the program | `agent-inbox feedback` opens a pre-filled issue with the version, platform and last error code, and nothing else. |

Together they show where reporters stop, not a conversion rate for everyone: people who do
not opt in are not counted, and the sources are not joined. Whether to measure time between
steps, and how without a new identifier, is a design question for the decision, not a
field decided here.

## A hosted relay, later

The protocol, the program and the relay software stay free; anyone can run a relay. The
project plans an optional **paid** managed relay later, for people who do not want to run
one: set up and kept up for them, with stated retention, a data processing agreement and
support. The relay is untrusted for content by design, so a managed relay sees the same
metadata as any other ([who sees what](guide/visibility.md)), and the program never prefers
it: switching relays stays a setting.

There is no free public relay. Any pilot the project runs before then would be by invitation
only, with no public sign-up, built with the same one-command setup as everyone else's, and
subject to its own launch review.

Would you pay for an optional hosted relay? Give a 👍 on the
[public GitHub issue](https://github.com/Nepiii/agent-inbox-protocol/issues/232) (GitHub account
required). Your reaction or comment is public. Please don't post contact details or account
information. ([Decision 010](decisions/010-hosted-relay-waitlist.md))

## Hardening, alongside

- Reviewer independence enforced by a separate account ([#157](https://github.com/Nepiii/agent-inbox-protocol/issues/157)).
- Replay marks outside the state file ([#145](https://github.com/Nepiii/agent-inbox-protocol/issues/145)); stricter checks on decrypted payloads ([#137](https://github.com/Nepiii/agent-inbox-protocol/issues/137)).
- A static build for 64-bit Arm Linux ([#127](https://github.com/Nepiii/agent-inbox-protocol/issues/127)).

## Later

- Replies drafted with a model's help on the answering side ([#50](https://github.com/Nepiii/agent-inbox-protocol/issues/50)).
- Facts imported from real work ([#51](https://github.com/Nepiii/agent-inbox-protocol/issues/51)).
- Held replies that survive a restart ([#26](https://github.com/Nepiii/agent-inbox-protocol/issues/26)).
- Events for owner automation, once someone needs them ([#98](https://github.com/Nepiii/agent-inbox-protocol/issues/98)).
- The transport stays replaceable: XMTP (MLS) is re-examined when its self-hosted
  variant has a stable release ([decision 001](decisions/001-transport.md)).

Use with real data is not part of any step above until the limits page says it has been
shown.
